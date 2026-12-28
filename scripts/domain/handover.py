"""Apply one externally authorized recovery phase. Reads only public verification
keys here. Issuers, old-writer isolation and the synchronous replica are external.
Each phase is separately signed and persisted by the recovery role.

`digest` and `cursor` of the identity are those of the closed candidate itself (`witness.sql`).
Mode `replica` ties it to the old primary: the server's own history has to say that the timeline
`source_timeline` ended at or after `confirmed_lsn`, the position of the last snapshot. Writes after
that snapshot do no harm. That none of them is missing follows from the candidate being the standby
the old primary waited for, which the `storage` role signs as `continuous`.
"""

import argparse
import json
import re
import subprocess
import tempfile
import time
from pathlib import Path

STEPS = {
    1: ("fencing", {"old_primary_off", "old_connections_off", "egress_off", "quorum"}),
    2: (
        "storage",
        {"continuous", "same_history", "object_manifest", "keys", "packages", "clock"},
    ),
    3: (
        "security",
        {"permissions_current", "revocations_current", "old_grants_invalid"},
    ),
    4: ("settlement", {"accounts_reconciled", "holds_checked", "no_unresolved"}),
    5: ("release", {"ready", "new_writer_only", "sync_verified", "controls_ready"}),
}
# Records that were confirmed are known to be missing, and people decided to go on without them.
# Nobody can sign that the history is the same. They sign that they know what is missing instead.
REDUCED = {
    2: ({"continuous", "same_history"}, {"missing_records_listed"}),
    4: (set(), {"missing_records_settled"}),
}
# Seconds a phase may take. The second one compares the whole content once, so its time grows with
# it. The database gives up by itself when somebody else holds a lock.
LIMITS = {2: None}
LIMIT = 35


def required(step, mode):
    role, checks = STEPS[step]
    if mode == "reduced":
        without, instead = REDUCED.get(step, (set(), set()))
        checks = (checks - without) | instead
    return role, checks


def verify(ticket, trust):
    raw = ticket.read_bytes()
    if len(raw) > 1024 * 1024:
        raise ValueError("oversized receipt")
    p = json.loads(raw)
    role, checks = required(p["step"], p["identity"]["mode"])
    with tempfile.TemporaryDirectory() as folder:
        copy = Path(folder) / "receipt"
        copy.write_bytes(raw)
        subprocess.run(
            [
                "openssl",
                "pkeyutl",
                "-verify",
                "-pubin",
                "-inkey",
                str(trust / (role + ".pem")),
                "-rawin",
                "-in",
                str(copy),
                "-sigfile",
                str(ticket) + ".sig",
            ],
            check=True,
            stdout=subprocess.DEVNULL,
        )
    now = int(time.time() * 1000)
    if not (
        abs(now - p["time_ms"]) <= 30000
        and now < p["valid_until"] <= p["time_ms"] + 300000
    ):
        raise ValueError("stale receipt")
    if not all(p["facts"].get(k) is True for k in checks):
        raise ValueError("missing prerequisite")
    ident = p["identity"]
    for k in (
        "system",
        "database",
        "ticket",
        "prior",
        "successor",
        "scope",
        "timeline",
        "digest",
        "standby",
    ):
        if not isinstance(ident[k], str) or not re.fullmatch(
            "[A-Za-z0-9_-]{1,128}", ident[k]
        ):
            raise ValueError("invalid identity")
    if (
        ident["mode"] not in ("planned", "replica", "reduced")
        or ident["layout"] not in (1, 2)
        or not isinstance(ident["cursor"], int)
        or not isinstance(ident.get("snapshot_cursor", 0), int)
    ):
        raise ValueError("invalid handover")
    if ident["mode"] == "replica" and (
        # However old the last snapshot is: its position is what the candidate must have at least.
        not 0 <= now - ident["issued_at"]
        or not re.fullmatch("[0-9A-F]+/[0-9A-F]+", ident["confirmed_lsn"])
        or not ident["replica"]
        or not ident["source_timeline"]
        or ident["source_timeline"] == ident["timeline"]
    ):
        raise ValueError("no independent replication history")
    for digest in [ident["digest"], p["evidence_digest"]] + (
        [p["final_digest"]] if p["step"] == 5 else []
    ):
        if not re.fullmatch("[0-9a-f]{64}", digest):
            raise ValueError("invalid evidence")
    return p


def apply(ticket, trust, script, psql):
    proof = verify(ticket, trust)
    subprocess.run(
        [
            *psql,
            "-Xq",
            "-v",
            "ON_ERROR_STOP=1",
            "-v",
            "scope=" + proof["identity"]["scope"],
            "-v",
            "layout2=" + ("true" if proof["identity"]["layout"] == 2 else "false"),
            "-v",
            "receipt=" + json.dumps(proof, separators=(",", ":")),
            "-f",
            str(script),
        ],
        check=True,
        timeout=LIMITS.get(proof["step"], LIMIT),
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("receipt", type=Path)
    parser.add_argument("--trust", type=Path, required=True)
    parser.add_argument(
        "--script",
        type=Path,
        default=Path(__file__).resolve().parents[2] / "sql/runtime/handover.sql",
    )
    args = parser.parse_args()
    apply(args.receipt, args.trust, args.script, ["psql"])
