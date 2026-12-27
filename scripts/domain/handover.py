"""Apply one externally authorized recovery phase. Reads only public verification
keys here. Issuers, old-writer isolation and the synchronous replica are external.
Each phase is separately signed and persisted by the recovery role.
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


def verify(ticket, trust):
    raw = ticket.read_bytes()
    if len(raw) > 1024 * 1024:
        raise ValueError("oversized receipt")
    p = json.loads(raw)
    role, checks = STEPS[p["step"]]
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
        ident["mode"] not in ("planned", "replica")
        or ident["layout"] not in (1, 2)
        or not isinstance(ident["cursor"], int)
    ):
        raise ValueError("invalid handover")
    if ident["mode"] == "replica" and (
        not 0 <= now - ident["issued_at"] <= 300000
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
        timeout=35,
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
