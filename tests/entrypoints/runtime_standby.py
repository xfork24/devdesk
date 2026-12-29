"""A PostgreSQL synchronous WAL receiver and operator-fenced promotion."""

import json
import os
import subprocess
import tempfile
import time
import uuid
from contextlib import ExitStack
from pathlib import Path
from urllib.parse import urlsplit

from domain_runtime import DATABASE, ROOT, infrastructure, lease, until
from runtime_cutover import db, switch_writer
from runtime_pool import Pool, stop


def docker(*args, data=b"", password=None, check=True):
    env = os.environ.copy()
    if password:
        env["PGPASSWORD"] = password
    return (
        subprocess.run(
            ["docker", *args],
            input=data,
            stdout=subprocess.PIPE,
            stderr=None if check else subprocess.DEVNULL,
            env=env,
            check=check,
            timeout=65,
        )
        .stdout.decode()
        .strip()
    )


def replicate(cleanup, primary, name, database, *, promoted=False, lifetime=1800):
    network = name + "-net"
    docker("network", "create", network)
    cleanup.callback(docker, "network", "rm", network, check=False)
    # Docker publishes the port of a container through the network that is its default gateway. When
    # another one takes over, a random host port is allocated anew and the address in use goes
    # nowhere. Names decide between equals, so say that this network never takes over.
    published = docker("port", primary, "5432/tcp")
    docker("network", "connect", "--gw-priority", "-1", "--alias", "source", network, primary)
    moved = docker("port", primary, "5432/tcp")
    assert moved == published, f"the published port moved from {published} to {moved}"
    cleanup.callback(docker, "network", "disconnect", network, primary, check=False)
    password = urlsplit(database).password
    docker(
        "run",
        *cleanup.enter_context(lease("standby", DATABASE)),
        "--name",
        name,
        "--network",
        network,
        "--rm",
        "-d",
        "-u",
        "postgres",
        "-p",
        "127.0.0.1::5432",
        "-e",
        "PGPASSWORD",
        "postgres:17-alpine",
        "sleep",
        str(lifetime),
        password=password,
    )
    ip = docker(
        "inspect",
        "-f",
        "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}",
        name,
    )
    docker(
        "exec",
        "-i",
        *(["-e", "PGDATA=/tmp/replica"] if promoted else []),
        primary,
        "sh",
        "-ec",
        'cat >> "$PGDATA/pg_hba.conf"',
        data=f"\nhost replication postgres {ip}/32 scram-sha-256\n".encode(),
    )
    db(primary, "-c", "SELECT pg_reload_conf()")
    docker(
        "exec",
        name,
        "pg_basebackup",
        "-h",
        "source",
        "-U",
        "postgres",
        "-D",
        "/tmp/replica",
        "-R",
        "-X",
        "stream",
        "-c",
        "fast",
        "-w",
    )
    docker(
        "exec", name, "pg_ctl", "-D", "/tmp/replica", "-l", "/tmp/pg.log", "-w", "start"
    )
    db(primary, "-c", "ALTER SYSTEM SET synchronous_standby_names='*'")
    db(primary, "-c", "SELECT pg_reload_conf()")
    until(
        lambda: (
            db(primary, "-c", "SELECT sync_state FROM pg_stat_replication") == "sync"
        )
    )
    assert db(name, "-c", "SELECT pg_is_in_recovery()") == "t"
    port = docker("port", name, "5432/tcp").split(":")[-1]
    return f"postgresql://postgres:{password}@127.0.0.1:{port}/postgres"


def exercise(args):
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp)
        with (
            infrastructure(home) as (source, cfg),
            ExitStack() as cleanup,
            Pool(home, cfg, args) as pool,
        ):
            standby = "wal-" + uuid.uuid4().hex
            pool.start("control")
            worker = pool.start("runtime")
            database = replicate(cleanup, source, standby, cfg["database"])
            for name in (source, standby):
                docker("cp", str(ROOT / "sql/runtime"), f"{name}:/tmp/runtime")
            entries = []
            for i in range(3):
                if i == 2:
                    stop(worker)
                payload = {
                    "input": {"title": f"wal-{i}"},
                    "request_key": uuid.uuid4().hex,
                }
                rid = pool.rpc("submit", **payload)["request_id"]
                if i < 2:
                    pool.wait(rid, "completed")
                    pool.archive(rid)
                entries.append((payload, rid))
            # A fresh source proof is mandatory. If no witness is possible the
            # standby stays disabled even after PostgreSQL has been promoted.
            before = time.monotonic()
            db(
                source,
                "-c",
                "SET synchronous_commit='remote_apply'; UPDATE runtime_authority SET enabled=false",
            )
            scope, marker = db(
                source, "-c", "SELECT scope,cursor FROM runtime_authority"
            ).split("|")
            proof = db(source, "-v", f"scope={scope}", "-f", "/tmp/runtime/witness.sql")
            assert len(proof) == 64
            assert db(standby, "-c", "SELECT enabled FROM runtime_authority") == "f"
            # The source is an isolated disposable Docker container from infrastructure().
            # No agent or process using the former generation can gain a new lease.
            docker("kill", source)
            docker("exec", standby, "pg_ctl", "-D", "/tmp/replica", "-w", "promote")
            assert db(standby, "-c", "SELECT pg_is_in_recovery()") == "f"
            generation = uuid.uuid4().hex
            old = pool.cfg["generation"]
            assert not switch_writer(standby, scope, old, generation, marker, "0" * 64)
            assert db(standby, "-c", "SELECT enabled FROM runtime_authority") == "f"
            assert (
                switch_writer(standby, scope, old, generation, marker, proof)
                == generation
            )
            pool.cfg.update(generation=generation, database=database)
            pool.start("control")
            elapsed = time.monotonic() - before
            health = pool.rpc("health", "admin")
            assert health["active"] == 1
            pool.start("runtime")
            for payload, rid in entries:
                assert pool.rpc("submit", **payload)["request_id"] == rid
                pool.wait(rid, "completed")
                events = pool.archive(rid)["events"]
                assert sum(e["type"] == "request.completed" for e in events) == 1
            result = {
                "accepted": len(entries),
                "pending_at_cutover": health["active"],
                "lost": 0,
                "blank_proof_rejected": True,
                "source_cursor": marker,
                "new_control_seconds": elapsed,
                "backlog_drained_seconds": time.monotonic() - before,
            }
            print(result, flush=True)
            (args.out / "standby.json").write_text(json.dumps(result, indent=2))
