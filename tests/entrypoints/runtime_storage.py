"""Isolated storage benchmark. Requires psycopg[binary], psutil and test infrastructure."""

import argparse
import hashlib
import json
import math
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from statistics import median

import psutil
import psycopg
from domain_runtime import ROOT, infrastructure
from runtime_cutover import db
from runtime_pool import Pool, stop
from runtime_transactions_http import Scene


def sample(values):
    values = sorted(values)
    return [round(values[math.ceil(len(values) * q) - 1], 3) for q in (0.5, 0.95, 0.99)]


def identity(value):
    return hashlib.sha256(value.encode()).hexdigest()


def stat(conn):
    return conn.execute(
        "SELECT pg_current_wal_insert_lsn()::text, (blks_hit+blks_read)*8192 FROM pg_stat_database WHERE datname=current_database()"
    ).fetchone()


def locks(url, ready, end, out):
    with psycopg.connect(url, autocommit=True) as conn:
        while not end.is_set():
            v = conn.execute("""SELECT count(*) FILTER (WHERE wait_event_type='Lock'),
                coalesce(max(extract(epoch FROM clock_timestamp()-query_start)*1000) FILTER (WHERE wait_event_type='Lock'),0)
              FROM pg_stat_activity WHERE datname=current_database() AND pid<>pg_backend_pid()""").fetchone()
            out.append((v[0], float(v[1])))
            ready.set()
            end.wait(0.01)


def ledger(history):
    data = {
        k: {}
        for k in [
            "commands",
            "operations",
            "inventory",
            "holds",
            "postings",
            "aliases",
            "parents",
            "inbox",
            "stops",
            "child_receipts",
            "remote",
        ]
    }
    data["stopped"] = []
    for i in range(history):
        data["commands"][identity(f"cmd{i}")] = {
            "fingerprint": identity(f"fingerprint{i}"),
            "result": {"digest": identity(f"result{i}"), "stage": "applied"},
        }
    return data


def prepare(args, name, conn, pool, history):
    import subprocess

    from psycopg.types.json import Jsonb

    pool.cfg.update(transaction_only=True)
    ctrl = pool.start("control")
    scope = conn.execute(
        "SELECT scope FROM runtime_authority WHERE generation=%s",
        (pool.cfg["generation"],),
    ).fetchone()[0]
    users = []
    for _ in range(args.jobs):
        s = Scene(pool.url, pool.cfg)
        s.new()
        users.append(s)
    conn.execute(
        """INSERT INTO runtime_record(scope,kind,key,body) VALUES(%s,'meta','transactions',%s)
                   ON CONFLICT(scope,kind,key) DO UPDATE SET body=excluded.body""",
        (scope, Jsonb(ledger(history))),
    )
    if args.v2:
        stop(ctrl)
        subprocess.run(
            ["docker", "cp", str(ROOT / "sql/runtime"), f"{name}:/tmp/runtime"],
            check=True,
        )
        for file in ["002", "backfill", "activate"]:
            db(name, "-v", f"scope={scope}", "-f", f"/tmp/runtime/{file}.sql")
        ctrl = pool.start("control")
    return scope, users, ctrl


def exercise(args, name, conn, pool, history):
    scope, users, ctrl = prepare(args, name, conn, pool, history)
    controls = [ctrl]
    urls = [pool.url]
    url = pool.cfg["database"]

    def pending():
        return conn.execute(
            "SELECT count(*) FROM runtime_record WHERE scope=%s AND kind='archive' AND due IS NOT NULL",
            (scope,),
        ).fetchone()[0]

    # Claim after fixture installation, not in the measured interval.
    for s in users:
        s.url = pool.url
        s.claim()

    for count in [1, 4, 8]:
        while len(controls) < count:
            controls.append(pool.start("control"))
            urls.append(pool.url)

        def cpu():
            return sum(sum(psutil.Process(c.pid).cpu_times()[:2]) for c in controls)

        for round_no in range(args.rounds):
            for hot in [False, True]:
                case = f"{history}-{count}-{round_no}-{hot}"
                done = threading.Event()
                ready = threading.Event()
                measured = []

                def send(i, case=case, hot=hot, count=count):
                    s = users[i]
                    s.url = urls[i % count]
                    key = identity(case if hot else f"{case}-{i}")
                    spec = s.specification(key, "charge")
                    t = time.monotonic()
                    try:
                        res = s.command(
                            "worker",
                            "plan",
                            spec=spec,
                            cmd_id=identity(f"run-{case}-{i}"),
                        )
                        assert len(res["digest"]) == 64
                        ok = True
                    except AssertionError as exc:
                        assert hot and "idempotency_conflict" in str(exc), exc
                        ok = False
                    return time.monotonic() - t, ok, key

                watcher = threading.Thread(
                    target=locks, args=(url, ready, done, measured), daemon=True
                )
                watcher.start()
                assert ready.wait(10)
                start_lsn, reads = stat(conn)
                c = cpu()
                begin = time.monotonic()
                try:
                    with ThreadPoolExecutor(8) as workers:
                        rows = list(workers.map(send, range(args.jobs)))
                finally:
                    done.set()
                elapsed = time.monotonic() - begin
                used = cpu() - c
                watcher.join(5)
                end_lsn, end_reads = stat(conn)
                wal = conn.execute(
                    "SELECT pg_wal_lsn_diff(%s,%s)", (end_lsn, start_lsn)
                ).fetchone()[0]
                success = [i for i, (_, ok, _) in enumerate(rows) if ok]
                assert len(success) == (1 if hot else args.jobs)
                i = success[0]
                audit = []
                for _ in range(3):
                    t = time.monotonic()
                    users[i].command("observer", "audit", key=rows[i][2])
                    audit.append((time.monotonic() - t) * 1000)
                record = {
                    "history": history,
                    "instances": count,
                    "hot": hot,
                    "round": round_no,
                    "jobs": args.jobs,
                    "commits": len(success),
                    "ops_s": round(args.jobs / elapsed, 2),
                    "cpu_ms": round(used * 1000, 2),
                    "latency_ms": sample([r[0] * 1000 for r in rows]),
                    "audit_ms": sample(audit),
                    "lock_samples": sum(row[0] for row in measured),
                    "oldest_wait_ms": round(max(row[1] for row in measured), 3),
                    "wal_bytes": int(wal),
                    "db_block_bytes": end_reads - reads,
                    "archive_pending": pending(),
                }
                print(json.dumps(record), flush=True)
                with (args.out / "rows.jsonl").open("a") as f:
                    f.write(json.dumps(record) + "\n")
        # A connection and process failure. Reopening must use the same facts.
        stop(controls[0])
        before = time.monotonic()
        controls[0] = pool.start("control")
        urls[0] = pool.url
        users[i].url = pool.url
        users[i].command("observer", "audit", key=rows[i][2])
        with (args.out / "recovery.jsonl").open("a") as f:
            f.write(
                json.dumps(
                    {
                        "instances": count,
                        "history": history,
                        "restart_ms": round((time.monotonic() - before) * 1000, 2),
                    }
                )
                + "\n"
            )
        for s in users:
            s.url = pool.url
            s.post("worker", {"op": "renew"})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", type=Path, default=ROOT / "target/debug/devdesk-host")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--v2", action="store_true")
    parser.add_argument("--jobs", type=int, default=16)
    parser.add_argument("--rounds", type=int, default=3)
    args = parser.parse_args()
    args.out = args.out.resolve()
    args.out.mkdir(parents=True, exist_ok=True)
    for f in ["rows.jsonl", "recovery.jsonl"]:
        (args.out / f).write_text("")
    with tempfile.TemporaryDirectory() as home:
        root = Path(home)
        with (
            infrastructure(root) as (name, cfg),
            psycopg.connect(cfg["database"], autocommit=True) as conn,
        ):
            for history in [8, 2048]:
                folder = root / str(history)
                folder.mkdir()
                with Pool(folder, cfg, args) as pool:
                    exercise(args, name, conn, pool, history)
    rows = [json.loads(r) for r in (args.out / "rows.jsonl").read_text().splitlines()]
    print("independent ops/s median", median(r["ops_s"] for r in rows if not r["hot"]))


if __name__ == "__main__":
    main()
