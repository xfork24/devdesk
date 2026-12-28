"""Prepare the first receipt of a handover from what Patroni and the servers say themselves.

Reads only. The `fencing` role checks the printed evidence, signs the receipt and applies it with
handover.py. Without a proof for every fact there is no receipt, only the list of what is missing.

  PGHOST=... python3 scripts/domain/fencing.py control.json identity.json --adapters-stopped > 1.json

  quorum               one member holds the leader lock, on the system and timeline of the identity,
                       in synchronous mode, and it runs the very server that psql reaches
  old_primary_off      every other member runs as a replica now, or people have switched it off
  old_connections_off  follows: Patroni restarts a server before it lets it be a replica
  egress_off           the scope is closed, so no adapter gets a permit, and people have stopped the
                       adapters that may still use one they had
"""

import argparse
import hashlib
import json
import shlex
import subprocess
import sys
import time
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ANSWER = 5


def ask(url):
    """Status and body of an answer, also of a refusal. `None`: there is no answer."""
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    try:
        with opener.open(url, timeout=ANSWER) as answer:
            return answer.status, json.load(answer)
    except urllib.error.HTTPError as error:
        try:
            return error.code, json.load(error)
        except ValueError:
            return error.code, None
    except (OSError, ValueError):
        return None, None


def query(psql, scope, started):
    text = """SELECT jsonb_build_object('system',(SELECT system_identifier::text FROM pg_control_system()),
      'timeline',lpad(upper(to_hex(runtime_timeline())),8,'0'),'primary',NOT pg_is_in_recovery(),
      'same_server',pg_postmaster_start_time()=nullif(:'started','')::timestamptz,
      'closed',(SELECT NOT enabled FROM runtime_authority WHERE scope=:'scope'))"""
    done = subprocess.run(
        [*psql, "-XAtq", "-v", "ON_ERROR_STOP=1", "-v", f"scope={scope}", "-v", f"started={started}"],
        input=text,
        text=True,
        capture_output=True,
        check=True,
        timeout=30,
    )
    return json.loads(done.stdout)


def gather(manager, identity, psql, switched_off):
    """What everybody says, and the facts that follow from it."""
    members = [url.rstrip("/") for url in manager["members"]]
    with ThreadPoolExecutor(max(1, 2 * len(members))) as pool:
        states = list(pool.map(ask, [m + "/patroni" for m in members]))
        locks = list(pool.map(ask, [m + "/leader" for m in members]))
    seen, holders, others = {}, [], []
    for member, (status, state), (lock, _) in zip(members, states, locks, strict=True):
        state = state or {}
        seen[member] = {
            "name": (state.get("patroni") or {}).get("name"),
            "cluster": (state.get("patroni") or {}).get("scope"),
            "role": state.get("role"),
            "state": state.get("state"),
            "timeline": state.get("timeline"),
            "system": state.get("database_system_identifier"),
            "started": state.get("postmaster_start_time"),
            "holds_lock": lock == 200,
            "answered": status is not None,
        }
        (holders if lock == 200 else others).append(member)
    rules = ask(holders[0] + "/config")[1] if len(holders) == 1 else None
    leader = seen[holders[0]] if len(holders) == 1 else {}
    server = query(psql, identity["scope"], leader.get("started") or "")
    synchronous = (rules or {}).get("synchronous_mode") in (True, "on")
    quorum = (
        synchronous
        and leader["cluster"] == manager["cluster"]
        and leader["role"] == "primary"
        and leader["system"] == identity["system"] == server["system"]
        and f"{leader['timeline'] or 0:08X}" == identity["timeline"] == server["timeline"]
        and server["primary"]
        and server["same_server"] is True
    )
    off = all(
        member in switched_off
        or seen[member]["role"] == "replica"
        and seen[member]["system"] == identity["system"]
        for member in others
    )
    facts = {"quorum": bool(quorum), "old_primary_off": bool(quorum and off)}
    facts["old_connections_off"] = facts["old_primary_off"]
    facts["closed"] = server["closed"] is True
    evidence = {
        "members": seen,
        "server": server,
        "synchronous": synchronous,
        "switched_off_by_people": sorted(switched_off),
    }
    return facts, evidence


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("config", type=Path, help="a deployment file with durability.manager")
    parser.add_argument("identity", type=Path, help="the identity all five receipts carry")
    parser.add_argument(
        "--switched-off", action="append", default=[], metavar="URL",
        help="a member people have switched off, so that it cannot come back by itself",
    )
    parser.add_argument("--adapters-stopped", action="store_true")
    parser.add_argument("--psql", type=shlex.split, default=["psql"], help=argparse.SUPPRESS)
    args = parser.parse_args()
    manager = json.loads(args.config.read_text())["durability"]["manager"]
    identity = json.loads(args.identity.read_text())
    off = {url.rstrip("/") for url in args.switched_off}
    unknown = off - {url.rstrip("/") for url in manager["members"]}
    if unknown:
        parser.error(f"not a member: {sorted(unknown)}")
    facts, evidence = gather(manager, identity, args.psql, off)
    facts["egress_off"] = facts.pop("closed") and args.adapters_stopped
    evidence["adapters_stopped_by_people"] = args.adapters_stopped
    print(json.dumps(evidence, indent=2), file=sys.stderr)
    missing = sorted(name for name, shown in facts.items() if not shown)
    if missing:
        sys.exit(f"no receipt, not shown: {', '.join(missing)}")
    now = int(time.time() * 1000)
    raw = json.dumps(evidence, sort_keys=True).encode()
    receipt = {
        "identity": identity,
        "step": 1,
        "time_ms": now,
        "valid_until": now + 240000,
        "facts": facts,
        "evidence_digest": hashlib.sha256(raw).hexdigest(),
        "evidence": evidence,
    }
    print(json.dumps(receipt))


if __name__ == "__main__":
    main()
