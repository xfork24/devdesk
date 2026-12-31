"""AH-10 and the object half of AH-04: a store that is away or silent, and how one is reached.
Nothing that is referenced is lost, and what had to wait is done after the return.

`--outage SECONDS` sets how long each outage lasts. The final acceptance takes 300."""

import argparse
import base64
import contextlib
import hashlib
import json
import os
import re
import runpy
import secrets
import shutil
import subprocess
import sys
import time

from domain_runtime import ROOT, port, until
from runtime_clients import Line, ask, refused, timed
from runtime_pictures import picture
from runtime_pool import stop
from runtime_saga import certificates
from runtime_scenes import main, scene

OUTAGE = 10


class Store:
    """A MinIO of this test that can go away and come back with what it had."""

    def __init__(self, pool, name, tls=None, **env):
        self.pool, self.name = pool, name
        self.home = pool.root / name
        (self.home / "data" / "runtime").mkdir(parents=True)
        self.port, self.tls = port(), tls
        self.access, self.secret = "user" + name, secrets.token_hex(20)
        self.env = {
            "MINIO_ROOT_USER": self.access,
            "MINIO_ROOT_PASSWORD": self.secret,
            "MINIO_BROWSER": "off",
            **env,
        }
        self.command = ["minio", "server", str(self.home / "data")]
        self.command += ["--address", f"127.0.0.1:{self.port}"]
        self.command += ["--console-address", f"127.0.0.1:{port()}"]
        if tls:
            certs = self.home / "certs"
            certs.mkdir()
            for source, target in (("cert", "public.crt"), ("key", "private.key")):
                shutil.copyfile(tls[source], certs / target)
            self.command += ["--certs-dir", str(certs)]
        self.start()

    def start(self):
        with (self.pool.out / f"{self.name}.log").open("ab") as log:
            self.process = subprocess.Popen(
                self.command, stdout=log, stderr=log, env={**os.environ, **self.env}
            )
        self.pool.callback(stop, self.process)
        scheme = "https" if self.tls else "http"
        live = ["curl", "-qkfs", "--max-time", "2"]
        live.append(f"{scheme}://127.0.0.1:{self.port}/minio/health/live")
        until(
            lambda: (
                subprocess.run(live, capture_output=True, check=False).returncode == 0
            )
        )

    def stop(self):
        stop(self.process)

    def cfg(self, at=None):
        return {
            "bucket": f"http://127.0.0.1:{at or self.port}/runtime",
            "access": self.access,
            "secret": self.secret,
        }

    def curl(self, path, *more, service="s3", region="us-east-1", scheme="http"):
        return subprocess.run(
            ["curl", "-qks", "--globoff", "--user", f"{self.access}:{self.secret}"]
            + ["--aws-sigv4", f"aws:amz:{region}:{service}", *more]
            + [f"{scheme}://127.0.0.1:{self.port}/{path}"],
            check=True,
            capture_output=True,
        ).stdout


@contextlib.contextmanager
def two(args, lines=False, **settings):
    """A deployment with two copies of every object, each store in a process of its own."""
    with scene(args, lease_ms=30000, **settings) as pool:
        stores = [Store(pool, name) for name in ("one", "two")]
        ways = [Line(store.port) for store in stores] if lines else []
        for way in ways:
            pool.callback(way.close)
        cfgs = [
            s.cfg(w.port if w else None) for s, w in zip(stores, ways or [None] * 2)
        ]
        quick = {"object_store": {"stall_ms": 3000}} if lines else {}
        pool.cfg.update(cfgs[0], **quick, mirror=cfgs[1] | quick)
        pool.start("control")
        pool.start("runtime")
        yield pool, stores, ways


def upload(pool, data=None):
    data = data or picture(os.urandom(1000))
    return data, ask(
        pool,
        "upload",
        name="meter.png",
        media_type="image/png",
        content_base64=base64.b64encode(data).decode(),
    )


def archived(pool, rid):
    entry = pool.rpc("archive", "admin", request_id=rid, metadata_only=True)
    return entry.get("sha256") and entry


def progress(pool):
    health = pool.rpc("health", "admin")
    return (
        health["counters"]["pending_archive"],
        health["progress"]["missing_replicas"],
        health["alerts"],
    )


def everywhere(pool, stores):
    """Every object the database names is in both stores and is what its digest says."""
    rows = json.loads(
        pool.sql(
            "SELECT jsonb_agg(jsonb_build_array(scope,key,body->>'physical')) FROM"
            " runtime_record WHERE kind='object' AND body->>'state'='pinned'"
        )
    )
    for scope, digest, physical in rows:
        for store in stores:
            raw = store.curl(f"runtime/{scope}/{physical}")
            assert hashlib.sha256(raw).hexdigest() == digest, (store.name, digest)
    return len(rows)


def outage(args):
    """AH-10: the first store is away, then both. Reads go on with one copy. What needs a file
    waits with a clear reason, and nothing that was promised is missing afterwards."""
    with two(args) as (pool, (one, second), _):
        _, (_, _, body) = upload(pool)
        file = body["result"]["file_id"]
        read = pool.submit("read", files=[file])
        assert pool.settled(read)["status"] == "completed"
        until(lambda: archived(pool, read))
        assert progress(pool)[:2] == (0, 0)

        one.stop()
        begun = time.monotonic()
        pool.archive(read)
        # The input of the step comes from the second store.
        again = pool.submit("read", files=[file])
        assert pool.settled(again)["status"] == "completed"
        lost, answer = upload(pool)
        assert refused(answer)["code"] == "object_unavailable", answer
        assert refused(answer)["outcome"] == "not_applied", answer
        done = [pool.submit(f"steps {n}") for n in range(1, 5)]
        for rid in done:
            assert pool.settled(rid)["status"] == "completed"
        until(lambda: progress(pool)[0] >= len(done))
        until(lambda: "object_degraded" in progress(pool)[2])
        time.sleep(max(0, OUTAGE - (time.monotonic() - begun)))
        print(
            f"one store away {time.monotonic() - begun:.0f}s: {progress(pool)}",
            flush=True,
        )

        second.stop()
        begun = time.monotonic()
        status, _, body = ask(pool, "archive", "admin", request_id=read)
        assert status == 503, body
        assert body["error"]["data"]["code"] == "object_unavailable", body
        waits = pool.submit("read", files=[file])
        held = until(
            lambda: pool.rpc("get", request_id=waits).get("last_step_error"), 60
        )
        assert held["code"] == "object_unavailable" and held["retryable"], held
        done.append(pool.submit("steps 2"))
        assert pool.settled(done[-1])["status"] == "completed"
        time.sleep(max(0, OUTAGE - (time.monotonic() - begun)))
        assert pool.rpc("get", request_id=waits)["status"] != "failed"
        print(
            f"both away {time.monotonic() - begun:.0f}s: {progress(pool)}", flush=True
        )

        # The copy with the older files alone, so that nothing depends on the order of return.
        second.start()
        assert pool.archive(read)
        one.start()
        took, row = timed(lambda: pool.settled(waits, 120))
        assert row["status"] == "completed", row
        # An archive that failed often waits up to five minutes for its next turn.
        drained, _ = timed(lambda: until(lambda: progress(pool)[:2] == (0, 0), 330))
        assert "object_degraded" not in progress(pool)[2]
        status, _, body = upload(pool, lost)[1]
        assert status == 200, body
        for rid in [read, again, waits, *done]:
            pool.archive(rid)
        print(
            f"the waiting step ends after {took:.0f}s, no backlog after {drained:.0f}s, "
            f"{everywhere(pool, (one, second))} objects in both stores",
            flush=True,
        )
        assert all(p.poll() is None for p in pool.processes)


def silent(args):
    """AH-04: a store takes connections and says nothing. A read turns to the other copy, a write
    ends within its limit, and nobody waits for the dead store again and again."""
    with two(args, lines=True) as (pool, stores, (first, other)):
        rid = pool.submit("plain")
        pool.settled(rid)
        until(lambda: archived(pool, rid))
        first.freeze()
        slow, _ = timed(lambda: pool.archive(rid))
        quick = min(timed(lambda: pool.archive(rid))[0] for _ in range(3))
        took, (_, answer) = timed(lambda: upload(pool))
        assert refused(answer)["code"] == "object_unavailable", answer
        print(
            f"first read {slow:.1f}s, the next ones {quick:.1f}s, a write ends after {took:.1f}s",
            flush=True,
        )
        assert slow < 15 and quick < 2.5 and took < 12, (slow, quick, took)
        other.freeze()
        took, (status, _, body) = timed(
            lambda: ask(pool, "archive", "admin", request_id=rid)
        )
        assert status == 503 and took < 20, (took, body)
        for line in (first, other):
            line.thaw()
        until(lambda: upload(pool)[1][0] == 200, 30)
        until(lambda: progress(pool)[:2] == (0, 0), 90)
        everywhere(pool, stores)


def damaged(args):
    """One copy is wrong or gone. The reader gets the right bytes, and both copies are right
    afterwards. As long as the first copy is right the second store is not even asked."""
    with two(args) as (pool, (one, second), _):
        data, (_, _, body) = upload(pool)
        digest = hashlib.sha256(data).hexdigest()
        name = pool.sql(
            f"SELECT scope||'/'||(body->>'physical') FROM runtime_record WHERE kind='object'"
            f" AND key='{digest}'"
        )
        file = body["result"]["file_id"]

        def check(change):
            change()
            assert (
                pool.settled(pool.submit("read", files=[file]))["status"] == "completed"
            )
            for store in (one, second):
                assert store.curl("runtime/" + name) == data, store.name

        check(lambda: one.curl("runtime/" + name, "-X", "DELETE"))
        damage = ("-X", "PUT", "--data-binary", "damaged")
        check(lambda: one.curl("runtime/" + name, *damage))
        assert progress(pool)[1] == 0
        # Nobody looks at the second copy, so a read costs one transfer.
        second.curl("runtime/" + name, "-X", "DELETE")
        pool.settled(pool.submit("read", files=[file]))
        assert b"NoSuchKey" in second.curl("runtime/" + name)


def temporary(store, region):
    """Credentials that end, from the token service of the store."""
    form = "Action=AssumeRole&Version=2011-06-15&DurationSeconds=900"
    raw = store.curl(
        "", "-X", "POST", "-d", form, service="sts", region=region, scheme="https"
    ).decode()

    def field(name):
        return re.search(f"<{name}>(.*?)</{name}>", raw)[1]

    names = ("AccessKeyId", "SecretAccessKey", "SessionToken", "Expiration")
    return {"Version": 1, **{name: field(name) for name in names}}


def reached(args):
    """A store as a cloud offers it: another region, the bucket in the name of the host, an
    authority of the company, credentials that end, and large files in parts."""
    with scene(args) as pool:
        names = "DNS:runtime.localhost,DNS:localhost,IP:127.0.0.1"
        tls = certificates(pool.root / "authority", names)
        region = "eu-central-1"
        store = Store(
            pool, "cloud", tls=tls, MINIO_REGION_NAME=region, MINIO_DOMAIN="localhost"
        )
        keys = pool.root / "keys.json"
        keys.touch(mode=0o600)
        keys.write_text(json.dumps(temporary(store, region)))
        common = {
            "region": region,
            "authority": str(pool.root / "authority" / "ca.pem"),
            "part_bytes": 5 << 20,
        }
        for key in ("access", "secret"):
            pool.cfg.pop(key)
        pool.cfg["bucket"] = f"https://runtime.localhost:{store.port}"
        pool.cfg["object_store"] = common | {"credentials_file": str(keys)}
        pool.start("control")
        data, (status, _, body) = upload(pool, picture(os.urandom((11 << 20) + 7)))
        assert status == 200, body
        physical = pool.sql(
            "SELECT scope||'/'||(body->>'physical') FROM runtime_record WHERE kind='object'"
            f" AND key='{hashlib.sha256(data).hexdigest()}'"
        )
        head = store.curl(
            "runtime/" + physical, "-I", region=region, scheme="https"
        ).decode()
        assert re.search(r'etag: "[0-9a-f]{32}-3"', head, re.IGNORECASE), head
        # The offline tools find the same key.
        inventory = runpy.run_path(str(ROOT / "scripts/domain/recovery_inventory.py"))
        assert inventory["download"](pool.cfg, *physical.split("/")) == data
        # The key is replaced under the running process, by nothing usable and then by a good one.
        good = keys.read_text()
        keys.write_text(good.replace(json.loads(good)["SessionToken"], "stolen"))
        assert refused(upload(pool)[1])["code"] == "object_unavailable"
        keys.write_text(json.dumps(temporary(store, region)))
        until(lambda: upload(pool)[1][0] == 200, 15)
        log = (pool.out / f"control-{pool.url.rsplit(':', 1)[1]}.log").read_text()
        told = [json.loads(line) for line in log.splitlines() if line.startswith("{")]
        away = [row for row in told if row["event"] == "objects.away"]
        assert away and away[0]["message"].startswith("HTTP 40"), log
        assert any(row["event"] == "objects.returned" for row in told), log
        assert all(row["store"].endswith(f"localhost:{store.port}") for row in away), log
        for secret in (store.secret, json.loads(good)["SecretAccessKey"], "stolen"):
            assert secret not in log
        # A file others may read is refused at the start.
        stop(pool.processes[-1])
        keys.chmod(0o644)
        with contextlib.suppress(AssertionError):
            pool.start("control")
        assert pool.processes[-1].wait(timeout=20) != 0
        pool.cfg["object_store"] = common | {"credentials_command": ["cat", str(keys)]}
        pool.start("control")
        pool.start("runtime")
        rid = pool.submit("read", files=[upload(pool)[1][2]["result"]["file_id"]])
        assert pool.settled(rid)["status"] == "completed"
        assert pool.archive(rid)


CASES = {"outage": outage, "silent": silent, "damaged": damaged, "reached": reached}
if __name__ == "__main__":
    own = argparse.ArgumentParser(add_help=False, allow_abbrev=False)
    own.add_argument("--outage", type=int, default=OUTAGE)
    known, sys.argv[1:] = own.parse_known_args()
    OUTAGE = known.outage
    main(__doc__, CASES)
