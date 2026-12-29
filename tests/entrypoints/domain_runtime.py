"""Opt-in invocation tests. Start only isolated local resources, never a user dataset."""

import argparse
import contextlib
import hashlib
import json
import os
import secrets
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts/domain"))
from docker_resources import DATABASE, lease

_ports = set()
_port_lock = threading.Lock()


def port():
    # The port is also part of the node ID, work directory and evidence name.
    # A stopped process can leave all three behind after its port is released.
    with _port_lock:
        for _ in range(64):
            with socket.socket() as sock:
                sock.bind(("127.0.0.1", 0))
                number = sock.getsockname()[1]
                if number not in _ports:
                    _ports.add(number)
                    return number
    raise RuntimeError("could not allocate a new port for this test run")


def until(fn, seconds=30):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        try:
            result = fn()
            if result:
                return result
        except OSError:
            pass
        time.sleep(0.1)
    raise AssertionError(f"timeout waiting for {fn}")


@contextlib.contextmanager
def infrastructure(root, controls=None):
    name = "devdesk-" + uuid.uuid4().hex
    secret = secrets.token_hex(24)
    run = subprocess.run
    with lease("postgres", DATABASE) as flags:
        run(
            [
                "docker",
                "run",
                "-d",
                "--rm",
                *flags,
                "--name",
                name,
                "-e",
                "POSTGRES_PASSWORD",
                "-p",
                "127.0.0.1::5432",
                "postgres:17-alpine",
            ],
            env={**os.environ, "POSTGRES_PASSWORD": secret},
            check=True,
            capture_output=True,
        )
        pg = (
            run(
                ["docker", "port", name, "5432/tcp"],
                text=True,
                check=True,
                capture_output=True,
            )
            .stdout.strip()
            .split(":")[-1]
        )
        until(
            lambda: (
                run(
                    [
                        "docker",
                        "exec",
                        name,
                        "pg_isready",
                        "-h",
                        "127.0.0.1",
                        "-U",
                        "postgres",
                    ],
                    capture_output=True,
                ).returncode
                == 0
            )
        )
        ep = f"127.0.0.1:{port()}"
        bucket = root / "minio" / "runtime"
        bucket.mkdir(parents=True)
        with (root / "storage.log").open("w") as log:

            def start_storage():
                return subprocess.Popen(
                    [
                        "minio",
                        "server",
                        str(bucket.parent),
                        "--address",
                        ep,
                        "--console-address",
                        f"127.0.0.1:{port()}",
                    ],
                    stdout=log,
                    stderr=log,
                    env={
                        **os.environ,
                        "MINIO_ROOT_USER": name,
                        "MINIO_ROOT_PASSWORD": secret,
                        "MINIO_BROWSER": "off",
                    },
                )

            server = start_storage()

            def restart():
                nonlocal server
                server = start_storage()
                until(
                    lambda: (
                        urllib.request.urlopen(
                            f"http://{ep}/minio/health/live", timeout=1
                        ).status
                        == 200
                    )
                )

            if controls is not None:
                controls.update(
                    stop=server.terminate, wait=server.wait, restart=restart
                )
            try:
                until(
                    lambda: (
                        urllib.request.urlopen(
                            f"http://{ep}/minio/health/live", timeout=1
                        ).status
                        == 200
                    )
                )
                cfg = {
                    "database": f"postgresql://postgres:{secret}@127.0.0.1:{pg}/postgres",
                    "bucket": f"http://{ep}/runtime",
                    "access": name,
                    "secret": secret,
                }
                store = {k: cfg[k] for k in ("bucket", "access", "secret")}
                yield name, cfg
                if out := os.environ.get("DEVDESK_INVARIANTS"):
                    from runtime_invariants import sweep

                    # What the suite left behind, whichever cases it ran.
                    try:
                        sweep(name, root, store, out)
                    except (AssertionError, OSError, ValueError) as error:
                        print("invariants: not read:", str(error)[:400], flush=True)
            finally:
                server.terminate()
                server.wait(timeout=10)


def baseline(root, name, cfg):
    cmd = [
        "docker",
        "exec",
        "-i",
        name,
        "psql",
        "-U",
        "postgres",
        "-Atq",
        "-v",
        "ON_ERROR_STOP=1",
    ]
    sql = """CREATE TABLE probe(id int primary key, epoch int, qty int check(qty>=0));
    INSERT INTO probe VALUES(1,1,1);
    BEGIN; UPDATE probe SET qty=0; ROLLBACK;
    UPDATE probe SET epoch=2 WHERE epoch=1;
    UPDATE probe SET qty=0 WHERE epoch=1;
    SELECT epoch,qty FROM probe;"""
    assert subprocess.check_output(cmd, input=sql, text=True).strip() == "2|1"
    raw = os.urandom(1024)
    path = cfg["bucket"] + "/" + hashlib.sha256(raw).hexdigest()
    config = root / "probe.curl"
    config.touch(mode=0o600)
    config.write_text(f'user = "{cfg["access"]}:{cfg["secret"]}"')
    curl = [
        "curl",
        "-q",
        "-fsS",
        "--config",
        str(config),
        "--aws-sigv4",
        "aws:amz:us-east-1:s3",
    ]
    subprocess.run(
        [*curl, "-X", "PUT", "--data-binary", "@-", path], input=raw, check=True
    )
    assert subprocess.check_output([*curl, path]) == raw
    print("R0 PostgreSQL rollback, stale epoch rejection and S3 digest roundtrip OK")


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument(
        "--topology", choices=["local", "processes", "machines"], required=True
    )
    p.add_argument("--suite", required=True)
    p.add_argument("--ha-soak-seconds", type=int, default=0,
                   help="HA only: sustained probes with synchronous standby and alternating faults (14400 for AH-18)")
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--host", type=Path, default=ROOT / "target/debug/devdesk-host")
    p.add_argument("--report", type=Path)
    p.add_argument(
        "--inspection-browser",
        action="store_true",
        help="D: review the corrected field in Chromium",
    )
    p.add_argument(
        "--recovery-target",
        action="store_true",
        help="E with 30 second lease and 35 second takeover gate",
    )
    p.add_argument(
        "--report-trust", type=Path, help="isolated runtime_candidate.json record"
    )
    args = p.parse_args()
    if args.ha_soak_seconds and (args.suite != "HA" or args.ha_soak_seconds < 133):
        p.error("--ha-soak-seconds requires HA and at least 133 seconds")
    args.out = args.out.resolve()
    args.out.mkdir(parents=True, exist_ok=True)
    if "," in args.suite:
        for suite in args.suite.split(","):
            cmd = [
                sys.executable,
                "-B",
                __file__,
                "--suite",
                suite,
                "--topology",
                args.topology,
                "--out",
                args.out / suite,
                "--host",
                args.host,
            ]
            if args.report:
                cmd.extend(["--report", args.report])
            subprocess.run(cmd, check=True)
        return
    if args.suite == "WAL":
        from runtime_standby import exercise

        exercise(args)
        return
    if args.suite == "HA":
        from runtime_ha import exercise

        exercise(args)
        return
    if args.suite == "S":
        from runtime_scheduler import exercise

        exercise(args)
        return
    if args.suite == "K":
        from runtime_cutover import exercise

        exercise(args)
        return
    if args.suite == "H":
        from runtime_webhook import exercise

        exercise(args)
        return
    if args.suite in ("D", "Q", "V"):
        from runtime_inspection_cluster import SERVICE, begin, resume
        from runtime_pool import Pool, stop

        if not args.report:
            p.error("D requires --report ZIP")
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            with (
                infrastructure(root) as (database, cfg),
                Pool(root, cfg, args, SERVICE) as pool,
            ):
                if args.report_trust:
                    candidate = json.loads(args.report_trust.read_text())
                    assert candidate["signed"] == pool.cfg["digest"]
                    pool.cfg["trusted_keys"] = [candidate["trust"]]
                    pool.path.write_text(json.dumps(pool.cfg))
                    profile = root / "inspection-target.json"
                    profile.write_text(
                        json.dumps(
                            {
                                k: pool.cfg[k]
                                for k in ("service", "version", "trusted_keys")
                            }
                        )
                    )
                    with (pool.out / "preflight.json").open("w") as log:
                        subprocess.run(
                            [
                                "node",
                                ROOT / "sdk/domain/cli/devdesk-domain.mjs",
                                "preflight",
                                args.report.resolve(),
                                "--target",
                                profile,
                                "--host",
                                pool.host,
                            ],
                            cwd=ROOT,
                            stdout=log,
                            check=True,
                        )
                    assert json.loads((pool.out / "preflight.json").read_text())[
                        "checked"
                    ]
                if args.inspection_browser:
                    pool.cfg["web_root"] = str(ROOT / "web/dist/core")
                if args.suite == "V":
                    from runtime_ocr_gateway import gateway

                    gateway(pool)
                    return
                if args.suite == "Q":
                    from runtime_inspection_cluster import quotas

                    quotas(pool)
                    return
                control = pool.start("control")
                a = pool.start("runtime")
                token = pool.tokens["requester"]
                state = begin(pool.url, token, pool.scope, pool.out)
                stop(a)
                stop(control)
                pool.start("runtime")
                pool.start("control")
                result = resume(
                    pool.url,
                    token,
                    pool.scope,
                    pool.out,
                    state,
                    browser=pool if args.inspection_browser else None,
                )
                archive = pool.archive(state["request_id"])
                # Independent preflight with an empty PATH and no connection
                # settings. Keep only the replay verdict in the public report.
                from runtime_replay import offline

                replay_file = root / "inspection-archive.json"
                replay_file.write_text(json.dumps(archive))
                replay, error = offline(pool.host, replay_file)
                assert replay and replay["result"] == "equal", (error, replay)
                assert replay["events"] == len(archive["events"]) and replay["decided"] > 0
                checkpoint = archive["events"][-1]["checkpoint"]
                assert checkpoint["status"] == "completed"
                archived_files = {(f["kind"], f["reference"]["sha256"]) for f in checkpoint["files"]}
                assert ("final", result["sha256"]) in archived_files, archived_files
                assert ("input", result["image"]) in archived_files, archived_files
                replay_file.unlink()
                from runtime_cutover import db

                # The disposable DB contains only this inspection and its files.
                stats = {
                    "request_id": state["request_id"],
                    "package": pool.cfg["digest"],
                    "postgres": db(database, "-c", "SHOW server_version"),
                    "stored_checkpoint_bytes": int(
                        db(
                            database,
                            "-c",
                            "SELECT sum(pg_column_size(checkpoint)) FROM runtime_events",
                        )
                    ),
                    "history": db(
                        database,
                        "-c",
                        "SELECT count(*), sum(pg_column_size(checkpoint)) FROM runtime_history",
                    ),
                    "records": db(
                        database,
                        "-c",
                        "SELECT kind, count(*), sum(pg_column_size(body)) FROM runtime_record GROUP BY kind ORDER BY kind",
                    ).splitlines(),
                    # Count logical bytes once per content digest. A freshly
                    # pinned object can still be waiting for a reference scan.
                    # Report that separately from an uncommitted reservation.
                    "objects_by_state": db(
                        database,
                        "-c",
                        """SELECT body->>'state',
                                  coalesce(body->>'referenced', 'false'),
                                  count(*), sum((body->>'size')::bigint)
                           FROM runtime_record WHERE kind='object'
                           GROUP BY 1,2 ORDER BY 1,2""",
                    ).splitlines(),
                    "upload_metadata_bytes": int(db(
                        database, "-c",
                        """SELECT coalesce(sum(pg_column_size(body)), 0)
                           FROM runtime_record WHERE kind='upload'""",
                    )),
                    "archive_events": len(archive["events"]),
                    "archive_decisions": replay["decided"],
                    "archive_replay": replay["result"],
                    "archive_bytes": len(json.dumps(archive, separators=(",", ":"), ensure_ascii=False).encode()),
                    "objects_bytes_on_disk": sum(
                        f.stat().st_size
                        for f in (root / "minio" / "runtime").rglob("*")
                        if f.is_file()
                    ),
                }
                assert stats["objects_by_state"]
                assert int(stats["history"].split("|")[0]) == len(archive["events"])
                (pool.out / "inspection-storage.json").write_text(
                    json.dumps(stats, indent=2) + "\n"
                )
                from runtime_sdk import download

                download(pool, state["request_id"])
                receipt = json.loads((pool.out / "sdk-download.json").read_text())
                assert receipt["sha256"] == result["sha256"]
                print("D: inspection handoff and archive OK", result)
        return
    if args.suite == "C":
        from runtime_pool import Pool

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            with infrastructure(root) as (_, cfg), Pool(root, cfg, args) as pool:
                pool.cfg["transaction_only"] = True
                pool.path.write_text(json.dumps(pool.cfg))
                pool.start("control")
                peer = pool.url
                pool.start("control")
                subprocess.run(
                    [
                        sys.executable,
                        "-B",
                        Path(__file__).with_name("runtime_transactions_http.py"),
                        "--url",
                        pool.url,
                        "--peer",
                        peer,
                        "--config",
                        pool.path,
                        "--out",
                        args.out,
                    ],
                    check=True,
                )
        return
    if args.suite in ("J", "I", "U", "T", "G", "N", "L", "F", "R", "W"):
        from runtime_pool import Pool

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            with (
                infrastructure(root) as (name, cfg),
                Pool(root, cfg, args) as pool,
            ):
                if args.suite == "J":
                    from runtime_boundary import boundary

                    boundary(pool)
                elif args.suite == "I":
                    from runtime_campaign import campaign

                    campaign(pool)
                elif args.suite == "U":
                    from runtime_upgrade import upgrade

                    upgrade(pool, name)
                elif args.suite == "T":
                    from runtime_binding import transfer

                    transfer(pool)
                elif args.suite == "W":
                    from runtime_web import inspect

                    inspect(pool)
                elif args.suite in ("R", "F"):
                    from runtime_release import rollout

                    rollout(pool, feedback=args.suite == "F")
                elif args.suite == "G":
                    from runtime_agent import exercise

                    exercise(pool, name)
                elif args.suite == "N":
                    from runtime_nested import nested

                    nested(pool)
                elif args.suite == "L":
                    from runtime_capacity import capacity

                    capacity(pool)
        return
    if args.suite == "E":
        from runtime_recovery import recover
        from runtime_scenes import Scene

        with tempfile.TemporaryDirectory() as tmp:
            root, controls = Path(tmp), {}
            with (
                infrastructure(root, controls) as (name, cfg),
                Scene(
                    root,
                    name,
                    cfg,
                    args,
                    lease_ms=30000 if args.recovery_target else 3000,
                ) as pool,
            ):
                recover(pool, name, controls)
        return
    if args.suite == "B":
        from runtime_pool import Pool, handoff

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            with infrastructure(root) as (_, cfg), Pool(root, cfg, args) as pool:
                handoff(pool)
                from runtime_sdk import exercise

                exercise(pool)
        return
    if args.suite != "A":
        p.error("requested topology not implemented")
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        with infrastructure(root) as (name, cfg):
            baseline(root, name, cfg)
    subprocess.run(
        [
            sys.executable,
            str(Path(__file__).with_name("runtime_transactions.py")),
            "--out",
            str(args.out / "transactions"),
        ],
        check=True,
    )


if __name__ == "__main__":
    main()
