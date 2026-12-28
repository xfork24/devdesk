"""Audit what a deployment has removed from its history. Reads only.

Every reduced request left a signed statement that names the one before it. The chain is complete,
its end is signed with a key the auditor trusts, and together with the events that are still there
the statements cover every event exactly once. With `--store` the archived documents are read as
well: they have to hold the very events and records the statements are about.
Use PG service configuration for the connection.
"""

import argparse
import base64
import hashlib
import json
import re
import runpy
import subprocess
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
# A raw Ed25519 key becomes a public key file with this in front.
SPKI = bytes.fromhex("302a300506032b6570032100")
FIELDS = ("number", "events", "cursors")
QUERY = """SELECT jsonb_build_object('continuous',runtime_continuous('{scope}'),
 'cursor',(SELECT cursor FROM runtime_authority WHERE scope='{scope}'),
 'head',(SELECT to_jsonb(r) FROM runtime_retention r WHERE scope='{scope}'),
 'policies',(SELECT coalesce(jsonb_object_agg(revision,policy),'{{}}') FROM runtime_retention_policy
   WHERE scope='{scope}'),
 'archives',(SELECT coalesce(jsonb_agg(jsonb_build_object('entry',a.body,'record',
     EXISTS(SELECT 1 FROM runtime_record q WHERE q.scope=a.scope AND q.kind='request' AND q.key=a.key))
     ORDER BY (a.body#>>'{{compacted,number}}')::bigint),'[]')
   FROM runtime_record a WHERE a.scope='{scope}' AND a.kind='archive' AND a.body?'compacted'),
 'addresses',(SELECT coalesce(jsonb_object_agg(key,body->>'physical'),'{{}}') FROM runtime_record
   WHERE scope='{scope}' AND kind='object' AND body->>'state'='pinned'))"""


def check(condition, code):
    if not condition:
        raise ValueError(code)


def signed(statement, signature, public_key):
    """Whether this key signed the statement."""
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        raw = SPKI + base64.b64decode(public_key)
        pem = base64.b64encode(raw).decode()
        (root / "key").write_text(
            f"-----BEGIN PUBLIC KEY-----\n{pem}\n-----END PUBLIC KEY-----\n"
        )
        (root / "statement").write_text(statement)
        (root / "signature").write_bytes(base64.b64decode(signature))
        command = "openssl pkeyutl -verify -pubin -inkey key -rawin -in statement"
        return (
            subprocess.run(
                [*command.split(), "-sigfile", "signature"],
                cwd=root,
                capture_output=True,
            ).returncode
            == 0
        )


def positions(ranges):
    """The numbers in a multirange as PostgreSQL writes it."""
    return [
        n
        for low, high in re.findall(r"\[(\d+),(\d+)\)", ranges)
        for n in range(int(low), int(high))
    ]


def chain(scope, found, keys):
    """The statements in their order, each proven by the one after it."""
    check(found["continuous"], "history_incomplete")
    head, statements, previous = found["head"], [], None
    for number, archive in enumerate(found["archives"], 1):
        entry = archive["entry"]
        gone = entry["compacted"]
        said = json.loads(gone["statement"])
        check(
            said["scope"] == scope
            and said["number"] == number
            and said["previous"] == previous
            and said["request"] == entry["id"]
            and said["archive"] == entry["sha256"]
            and said["records"] == gone["records"]
            and said["events"] == len(positions(said["cursors"]))
            and all(said[k] == gone[k] for k in FIELDS),
            "statement_differs",
        )
        check(archive["record"] or not said["record_kept"], "record_missing")
        policy = found["policies"].get(str(said["policy"]))
        check(policy and policy["public_key"] == said["key"], "unknown_policy")
        previous = hashlib.sha256(gone["statement"].encode()).hexdigest()
        statements.append(said)
    if not statements:
        check(not head or head["number"] == 0, "chain_incomplete")
        return []
    check(
        head["number"] == len(statements)
        and head["digest"] == previous
        and head["through"] == statements[-1]["through"]
        and head["events"] == statements[-1]["total_events"],
        "chain_incomplete",
    )
    check(statements[-1]["key"] in keys, "untrusted_key")
    check(
        signed(head["statement"], head["signature"], statements[-1]["key"]),
        "invalid_signature",
    )
    return statements


def documents(scope, found, statements, store):
    """The documents hold what was removed."""
    download = runpy.run_path(str(HERE / "recovery_inventory.py"))["download"]

    def load(entry):
        parts = [p["sha256"] for p in entry.get("segments", [entry])]
        raw = b"".join(download(store, scope, found["addresses"][d]) for d in parts)
        check(hashlib.sha256(raw).hexdigest() == entry["sha256"], "archive_differs")
        return json.loads(raw)

    for said, archive in zip(statements, found["archives"]):
        events = load(archive["entry"])["events"]
        check(
            [e["revision"] for e in events] == list(range(1, len(events) + 1))
            and [e["cursor"] for e in events] == positions(said["cursors"]),
            "archive_differs",
        )
        check(load(said["records"])["request_id"] == said["request"], "archive_differs")


def audit(scope, keys, psql, store=None):
    check(re.fullmatch("[0-9a-f]{64}", scope), "invalid_scope")
    query = [*psql, "-XAtq", "-v", "ON_ERROR_STOP=1", "-c", QUERY.format(scope=scope)]
    found = json.loads(subprocess.check_output(query))
    statements = chain(scope, found, keys)
    if store:
        documents(scope, found, statements, store)
    return {
        "scope": scope,
        "cursor": found["cursor"],
        "requests": len(statements),
        "events": sum(s["events"] for s in statements),
        "documents_read": bool(store),
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scope")
    parser.add_argument(
        "--public-key", action="append", required=True, help="Base64, may be repeated"
    )
    parser.add_argument(
        "--store", type=Path, help="private Control file with the object store"
    )
    args = parser.parse_args()
    config = None
    if args.store:
        config = runpy.run_path(str(HERE / "catalog.py"))["private"](args.store)
    print(json.dumps(audit(args.scope, args.public_key, ["psql"], config)))
