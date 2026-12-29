"""HA exercise. Two isolated app nodes, local TLS edge, independent DB tunnels."""

import json
import math
import os
import secrets
import shutil
import signal
import socket
import ssl
import subprocess
import tempfile
import time
import uuid
from concurrent.futures import ThreadPoolExecutor
from http.client import HTTPException, HTTPSConnection
from pathlib import Path
from urllib.parse import urlencode, urlsplit

from domain_runtime import ROOT, infrastructure, port, until
from runtime_cutover import db
from runtime_pool import Pool, stop


def pki(home):
    def run(*args):
        subprocess.run(["openssl", *args], cwd=home, capture_output=True, check=True)

    run(
        "req",
        "-x509",
        "-newkey",
        "ec",
        "-pkeyopt",
        "ec_paramgen_curve:prime256v1",
        "-nodes",
        "-keyout",
        "ca.key",
        "-out",
        "ca.crt",
        "-days",
        "1",
        "-subj",
        "/CN=test-root",
        "-addext",
        "basicConstraints=critical,CA:true",
        "-addext",
        "keyUsage=critical,keyCertSign,cRLSign",
    )
    for name in ["ingress", "client", "nodea", "nodeb"]:
        server = name == "ingress"
        (home / "profile").write_text(
            "subjectAltName=IP:127.0.0.1,DNS:ingress\nauthorityKeyIdentifier=keyid:always\nsubjectKeyIdentifier=hash\nextendedKeyUsage=serverAuth\n"
            if server
            else "authorityKeyIdentifier=keyid:always\nsubjectKeyIdentifier=hash\nextendedKeyUsage=clientAuth\n"
        )
        run(
            "req",
            "-new",
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:prime256v1",
            "-nodes",
            "-keyout",
            name + ".key",
            "-out",
            "request",
            "-subj",
            f"/CN={name}",
        )
        run(
            "x509",
            "-req",
            "-in",
            "request",
            "-CA",
            "ca.crt",
            "-CAkey",
            "ca.key",
            "-CAcreateserial",
            "-days",
            "1",
            "-extfile",
            "profile",
            "-out",
            name + ".crt",
        )
        pem = home / (name + ".pem")
        pem.touch(mode=0o600)
        pem.write_bytes(
            (home / (name + ".crt")).read_bytes()
            + (home / (name + ".key")).read_bytes()
        )


def proxy(pool, label, listen, config):
    def start():
        conf = pool.root / (label + ".cfg")
        conf.write_text(f"""global
    nbthread 1
    maxconn 256
    log stdout format raw local0
    ssl-default-bind-options ssl-min-ver TLSv1.3
    ssl-default-server-options ssl-min-ver TLSv1.3
defaults
    mode tcp
    log global
    option tcplog
    timeout client 45s
    timeout server 45s
    timeout connect 1s
    timeout check 3s
    retries 0
{config}
""")
        with (pool.out / (label + ".log")).open("ab") as log:
            process = subprocess.Popen(
                ["haproxy", "-db", "-f", str(conf)],
                cwd=pool.root,
                stdout=log,
                stderr=log,
            )
        pool.callback(stop, process)

        def ready():
            assert process.poll() is None, f"failed {label}"
            with socket.create_connection(("127.0.0.1", listen), 1):
                return True

        until(ready)
        return process

    return start


def tunnels(pool, name):
    # Distinct identities with no ability to switch writer, truncate history
    # or edit event data. Never place generated passwords on a command line.
    db(name, data=b"CREATE ROLE runtime_application NOLOGIN;")
    db(
        name,
        "-v",
        "application=runtime_application",
        data=(ROOT / "sql/runtime/application.sql").read_bytes(),
    )
    assert (
        db(
            name,
            "-c",
            "SELECT has_column_privilege('runtime_application','runtime_authority','enabled','UPDATE') OR has_table_privilege('runtime_application','runtime_events','DELETE')",
        )
        == "f"
    )
    url = urlsplit(pool.cfg["database"])
    relay = port()
    proxy(
        pool,
        "relay",
        relay,
        f"""listen db
    bind 127.0.0.1:{relay} ssl crt ingress.pem ca-file ca.crt verify required
    tcp-request content reject unless {{ ssl_c_s_dn(cn) -m str nodea nodeb }}
    server pg 127.0.0.1:{url.port}""",
    )()
    result = {}
    for node in ["nodea", "nodeb"]:
        password = secrets.token_hex(24)
        db(
            name,
            data=f"CREATE ROLE {node} LOGIN PASSWORD '{password}' IN ROLE runtime_application;".encode(),
        )
        local = port()
        start = proxy(
            pool,
            node,
            local,
            f"""listen sql
    bind 127.0.0.1:{local}
    server relay 127.0.0.1:{relay} ssl crt {node}.pem ca-file ca.crt verify required verifyhost ingress""",
        )
        result[node] = {
            "url": f"postgresql://{node}:{password}@127.0.0.1:{local}/postgres",
            "proc": start(),
            "start": start,
        }
    return result


class Balancer:
    def __init__(self, pool, left, right):
        self.pool = pool
        self.port = port()
        self.ctx = ssl.create_default_context(cafile=str(pool.root / "ca.crt"))
        self.ctx.load_cert_chain(pool.root / "client.pem")
        self.nodes = set()
        self.retries = 0
        self.cursor = 0
        proxy(
            pool,
            "ingress",
            self.port,
            f"""listen service
    mode http
    bind 127.0.0.1:{self.port} ssl crt ingress.pem ca-file ca.crt verify required
    http-request deny unless {{ ssl_c_s_dn(cn) -m str client }}
    http-response set-header X-Control %[srv_name]
    option httpchk GET /health
    balance roundrobin
    server a 127.0.0.1:{left} check inter 250ms fall 2 rise 1
    server b 127.0.0.1:{right} check inter 250ms fall 2 rise 1""",
        )()
        until(lambda: self.send("/health", None)[0] == 200)
        try:
            con = HTTPSConnection(
                "127.0.0.1",
                self.port,
                context=ssl.create_default_context(cafile=str(pool.root / "ca.crt")),
                timeout=3,
            )
            con.request("GET", "/health")
            assert con.getresponse().status != 200
        except (OSError, HTTPException):
            pass
        finally:
            con.close()

    def send(self, path, body, role="requester"):
        con = HTTPSConnection("127.0.0.1", self.port, context=self.ctx, timeout=8)
        try:
            headers = {
                "Content-Type": "application/json",
                "Authorization": "Bearer " + self.pool.tokens[role],
            }
            con.request("GET" if body is None else "POST", path, body, headers)
            reply = con.getresponse()
            node = reply.getheader("X-Control")
            if node in ("a", "b"):
                self.nodes.add(node)
            return reply.status, reply.read()
        finally:
            con.close()

    def call(self, path, body=None, role="requester"):
        for attempt in range(6):
            try:
                status, raw = self.send(path, body, role)
                if status == 200:
                    return json.loads(raw)
                assert status in (502, 503, 504), (status, raw[:200])
            except (OSError, HTTPException):
                if attempt == 5:
                    raise
            if attempt < 5:
                self.retries += 1
                time.sleep(min(1.5, 0.2 * 2**attempt))
        raise AssertionError("failed probe")

    def rpc(self, method, actor="requester", **params):
        body = json.dumps(
            {"method": "service." + method, "params": dict(self.pool.scope, **params)}
        )
        return self.call("/rpc", body, actor)["result"]

    def next(self):
        page = self.call(
            "/service/feed?" + urlencode(dict(self.pool.scope, cursor=self.cursor))
        )
        self.cursor = page["next_cursor"]
        return page["items"]


def env_port(process):
    return int(process.args[-1])


def restart(pool, old):
    label = f"control-{env_port(old)}"
    home = pool.root / label
    with (pool.out / (label + ".log")).open("ab") as f:
        proc = subprocess.Popen(
            old.args,
            cwd=home,
            env={
                **os.environ,
                "DEVDESK_CLUSTER_CONFIG": str(home / "cluster.json"),
                "DEVDESK_SDK": str(ROOT / "sdk/domain"),
            },
            stdout=f,
            stderr=f,
        )
    pool.callback(stop, proc)
    return proc


def partition(pool, nodes):
    a, b = nodes.values()
    pool.cfg["database"] = a["url"]
    old = pool.start("runtime")
    for _ in range(6):
        rid = pool.rpc(
            "submit", input={"title": "isolated"}, request_key=uuid.uuid4().hex
        )["request_id"]
        while (state := pool.rpc("get", request_id=rid)["status"]) == "queued":
            time.sleep(0.005)
        if state == "running":
            os.kill(old.pid, signal.SIGSTOP)
            if pool.rpc("get", request_id=rid)["status"] == "running":
                break
            os.kill(old.pid, signal.SIGCONT)
    else:
        raise AssertionError("no running worker")
    before = time.monotonic()
    try:
        stop(a["proc"])
        pool.cfg["database"] = b["url"]
        peer = pool.start("runtime")
        pool.wait(rid, "completed")
        elapsed = time.monotonic() - before
        assert elapsed < 35
        a["proc"] = a["start"]()
    finally:
        os.kill(old.pid, signal.SIGCONT)
    time.sleep(0.6)
    events = pool.rpc("events", "admin", request_id=rid)
    assert [e["epoch"] for e in events if e["type"] == "request.started"] == [1, 2]
    assert sum(e["type"] == "request.completed" for e in events) == 1
    return old, peer, elapsed, rid


def summary(values):
    values = sorted(values)
    return {
        k: round(values[math.ceil(p * len(values)) - 1], 2)
        for p, k in [(0.50, "p50"), (0.95, "p95"), (0.99, "p99"), (1, "max")]
    }


def measure(pool, name, second, nodes, recent):
    rss = []
    for proc in nodes:
        assert proc.poll() is None
        rss.append(int(subprocess.check_output(["ps", "-o", "rss=", "-p", str(proc.pid)])))
    values = db(name, "-c", """
        SELECT pg_database_size(current_database()),
            (SELECT count(*) FROM pg_stat_activity WHERE datname=current_database()),
            (SELECT count(*) FROM runtime_record WHERE kind='request'),
            (SELECT count(*) FROM pg_stat_replication WHERE sync_state='sync')
    """)
    size, connections, requests, sync = map(int, values.split("|"))
    assert sync == 1, values
    row = dict(second=second, rss_kib=rss, database_bytes=size, connections=connections,
               requests=requests, synchronous=sync)
    if recent:
        row["end_to_end_ms"] = summary([f.result()[2] for f in recent])
    with (pool.out / "ha-samples.jsonl").open("a") as report:
        print(json.dumps(row), file=report)
    return row


def drain_feed(edge, delivered):
    # One probe produces several events, but a feed page holds at most
    # one. Catch up each tick, including empty pages that move the cursor.
    for _ in range(16):
        before = edge.cursor
        for event in edge.next():
            if event["type"] == "request.completed":
                assert event["request_id"] not in delivered
                delivered.add(event["request_id"])
        if edge.cursor == before:
            return True
        assert edge.cursor > before
    return False


def soak(pool, nodes, left, right, old, peer, edge, name, duration):
    # Issue one probe per second, independent of the duration of any one probe.
    def probe(i):
        before = time.monotonic()
        payload = {"input": {"title": f"probe-{i}"}, "request_key": f"probe-{i}"}
        accepted = edge.rpc("submit", **payload)
        latency = time.monotonic() - before
        if duration:
            # Keep each first acknowledgment outside both databases, even if
            # the repeat call or a subsequent fault interrupts this probe.
            with (pool.out / "ha-acknowledged.jsonl").open("a") as f:
                f.write(json.dumps({"id": accepted["request_id"], "index": i,
                                    "title": payload["input"]["title"],
                                    "elapsed": time.monotonic() - start}) + "\n")
        assert edge.rpc("submit", **payload) == accepted
        key = accepted["request_id"]

        def poll():
            r = edge.rpc("get", request_id=key)
            assert r["status"] != "failed", r
            return r if r["status"] == "completed" else None

        assert until(poll, 35)["result"]["title"] == f"probe-{i}"
        elapsed = time.monotonic() - before
        events = edge.rpc("events", "admin", request_id=key)
        assert sum(e["type"] == "request.completed" for e in events) == 1
        h = edge.rpc("health", "admin")
        return (key, latency * 1000, elapsed * 1000, h["active"])

    if duration:
        for filename in ["ha-acknowledged.jsonl", "ha-samples.jsonl"]:
            (pool.out / filename).touch(exist_ok=False)
    faults = []
    samples = []
    schedule = []
    delivered = set()

    start = time.monotonic()
    with ThreadPoolExecutor(8) as executor:
        for i in range(duration + 1 if duration else 133):
            time.sleep(max(0, start + i - time.monotonic()))
            if duration:
                # Start after a minute of baseline. Keep both failure domains
                # present throughout. Rotate the affected process every 10 min.
                if i % 600 == 60:
                    target = "control" if (i // 600) % 2 == 0 else "runtime"
                    victim = left if target == "control" else old
                    assert victim.poll() is None
                    victim.kill()
                    victim.wait(timeout=10)
                    faults.append({"role": target, "second": time.monotonic() - start})
                if i % 600 == 63:
                    if faults[-1]["role"] == "control":
                        left = restart(pool, left)
                    else:
                        pool.cfg.update(database=nodes["nodea"]["url"])
                        old = pool.start("runtime")
                if i % 60 == 0 and i % 600 != 60:
                    samples.append(measure(pool, name, i, [left, right, old, peer], schedule[-65:-5]))
            elif i == 60:
                stop(left)
            elif i == 63:
                left = restart(pool, left)
            elif i == 66:
                stop(old)
            elif i == 68:
                pool.cfg.update(database=nodes["nodea"]["url"])
                old = pool.start("runtime")
            elif i == 71:
                assert left.poll() is None and old.poll() is None
                stop(right)
                stop(peer)
                stop(nodes["nodeb"]["proc"])
                for role, proc in [("control", right), ("runtime", peer)]:
                    shutil.rmtree(pool.root / f"{role}-{env_port(proc)}")
            schedule.append(executor.submit(probe, i))
            drain_feed(edge, delivered)
            if i % 15 == 0:
                for f in schedule[-17:-2]:
                    f.result()
                print("HA probes", i, flush=True)
        jobs, latency, elapsed, backlog = zip(*(f.result() for f in schedule))
    assert len(set(jobs)) == len(schedule)
    assert edge.nodes == {"a", "b"}
    until(lambda: drain_feed(edge, delivered), 35)
    missing = set(jobs) - delivered
    assert not missing, (len(missing), edge.cursor, sorted(missing)[:5])
    extra = {}
    affected = elapsed[60:73]
    if duration:
        affected = [value for i, value in enumerate(elapsed) if 60 <= i % 600 < 73]
        confirmed = [json.loads(line) for line in (pool.out / "ha-acknowledged.jsonl").read_text().splitlines()]
        assert len(confirmed) == len(jobs)
        assert all(jobs[r["index"]] == r["id"] for r in confirmed)
        # Compare the client's confirmed IDs and content to the standby, independently
        # of the Control snapshots and of any event-feed projection.
        def seen():
            rows = json.loads(db(pool.standby, "-c", """
                SELECT coalesce(jsonb_object_agg(r.key, r.body#>>'{input,title}'), '{}')
                FROM runtime_record r
                JOIN (SELECT scope, request_id FROM runtime_events
                      WHERE event->>'type' = 'request.completed'
                      GROUP BY scope, request_id HAVING count(*) = 1) c
                ON r.scope=c.scope AND r.key=c.request_id
                WHERE r.kind='request' AND r.body->>'status'='completed'
            """))
            return all(rows.get(r["id"]) == r["title"] for r in confirmed)

        until(seen, 35)
        assert len(faults) == len(range(60, duration + 1, 600))
        samples.append(measure(pool, name, duration, [left, right, old, peer], schedule[-60:]))
        extra = dict(faults=faults, duration_seconds=time.monotonic() - start,
                     confirmed_on_standby=len(jobs), samples=len(samples),
                     database_growth_per_probe=(samples[-1]["database_bytes"] -
                                                samples[0]["database_bytes"]) / len(jobs))
    return {
        **extra,
        "probes": len(jobs),
        "failures": 0,
        "retries": edge.retries,
        "submit_ms": summary(latency),
        "end_to_end_ms": summary(elapsed),
        "fault_ms": summary(affected),
        "highest_active": max(backlog),
        "controls": sorted(edge.nodes),
        "feed_cursor": edge.cursor,
        "confirmed_in_feed": len(jobs),
    }


def exercise(args):
    assert args.topology == "machines"
    primary = {}
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        pki(root)
        with (
            infrastructure(root, primary) as (name, cfg),
            infrastructure(root / "mirror") as (_, backup),
            Pool(root, cfg, args) as pool,
        ):
            pool.cfg.update(
                mirror={k: backup[k] for k in ["bucket", "access", "secret"]},
                queue_limit=32,
                concurrency=4,
            )
            nxt = secrets.token_hex(24)
            pool.cfg["tokens"][nxt] = {
                "principal": "reviewer",
                "role": "reviewer",
                "auth_epoch": 2,
            }
            duration = args.ha_soak_seconds
            if duration:
                from runtime_standby import replicate
                from runtime_takeover import pin

                pool.standby = "soak-" + uuid.uuid4().hex
                replicate(pool, name, pool.standby, cfg["database"], lifetime=duration + 1800)
                pool.cfg["durability"] = pin(name)
            stop(pool.start("control"))
            nodes = tunnels(pool, name)
            if duration:
                db(name, "-c", "GRANT pg_monitor TO nodea, nodeb")
            pool.cfg["database"] = nodes["nodea"]["url"]
            left = pool.start("control")
            pool.cfg["database"] = nodes["nodeb"]["url"]
            right = pool.start("control")
            old, peer, elapsed, rid = partition(pool, nodes)
            archive = pool.archive(rid)
            primary["stop"]()
            primary["wait"](timeout=10)
            try:
                assert pool.archive(rid) == archive
                assert "object_degraded" in pool.rpc("health", "admin")["alerts"]
            finally:
                primary["restart"]()
            until(
                lambda: (
                    pool.archive(rid) == archive
                    and "object_degraded" not in pool.rpc("health", "admin")["alerts"]
                )
            )
            edge = Balancer(pool, env_port(left), env_port(right))
            h = edge.rpc("health", "admin")
            assert h["limits"]["queue_limit"] == 32
            assert set(h["alerts"]) <= {"durability_off"}
            assert (
                edge.rpc(
                    "access.revoke",
                    "admin",
                    principal="reviewer",
                    role="reviewer",
                    expected_epoch=1,
                    command_id=uuid.uuid4().hex,
                )["epoch"]
                == 2
            )
            waiting = edge.rpc(
                "submit",
                input={"title": "approval"},
                request_key="approval",
                interaction_mode="interactive",
            )
            rid = waiting["request_id"]
            question = pool.wait(rid, "waiting_interaction")["interaction"]
            reply = {
                "request_id": rid,
                "interaction_id": question["interaction_id"],
                "revision": question["revision"],
                "command_id": uuid.uuid4().hex,
                "answer": {},
                "action": "confirm",
            }
            for _ in range(2):
                try:
                    edge.rpc("respond", "reviewer", **reply)
                except AssertionError as exc:
                    assert "denied" in str(exc)
                else:
                    raise AssertionError("revoked key accepted")
            pool.tokens["reviewer"] = nxt
            edge.rpc("respond", "reviewer", **reply)
            pool.wait(rid, "completed")
            print("partition, mirror read, mTLS, epoch rotation verified", flush=True)
            evidence = soak(pool, nodes, left, right, old, peer, edge, name, duration)
            evidence.update(
                takeover_seconds=elapsed,
                mirror_read=True,
                mtls=True,
                old_credential_rejected=True,
            )
            print(evidence, flush=True)
            (args.out / "ha.json").write_text(json.dumps(evidence, indent=2))
