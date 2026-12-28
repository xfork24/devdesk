"""AH-14 and AC-11: the rules of a deployment change while it runs, and a process that disagrees stops."""

import base64
import contextlib
import hashlib
import json
import secrets
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
import uuid
from concurrent.futures import ThreadPoolExecutor

import runtime_saga as saga
from domain_runtime import ROOT, until
from runtime_pool import post, stop
from runtime_registry import managed
from runtime_scenes import main, scene

SIGN = """
import { generateKeyPair, signZip } from "./sdk/domain/lib/sign.mjs";
import fs from "node:fs";
const [source, target, keyId] = process.argv.slice(1);
const keys = generateKeyPair();
const signer = { privateKeyPem: keys.privateKeyPem, keyId, publisher: "isolated" };
fs.writeFileSync(target, signZip(fs.readFileSync(source), signer).archive);
console.log(keys.publicKeyBase64);
"""
# One idle connection a second is enough to see that a token does not count any more.
SECONDS = 3


def digest(token):
    return hashlib.sha256(token.encode()).hexdigest()


class Rules:
    """What the administrators of one deployment do."""

    def __init__(self, pool):
        self.pool = pool
        self.second = secrets.token_hex(24)
        self.issued = [*pool.tokens.values(), self.second]
        pool.cfg["tokens"][self.second] = {"principal": "deputy", "role": "admin"}

    def call(self, method, token=None, url=None, **params):
        return post(
            url or self.pool.url,
            token or self.pool.tokens["admin"],
            "/rpc",
            {"method": "service." + method, "params": dict(self.pool.scope, **params)},
        )["result"]

    def show(self, **params):
        return self.call("policy", **params)

    def update(self, token=None, url=None, revision=None, command=None, **decision):
        """One decision at the revision in force."""
        if revision is None:
            revision = self.show(url=url)["revision"]
        return self.call(
            "policy.update",
            token,
            url,
            command_id=command or uuid.uuid4().hex,
            expected_revision=revision,
            reason="scenario",
            **decision,
        )

    def refused(self, reason, *args, **params):
        try:
            answer = self.update(*args, **params)
        except AssertionError as error:
            assert reason in str(error), error
        else:
            raise AssertionError(f"expected refusal: {reason}, got {answer}")

    def token(self):
        self.issued.append(secrets.token_hex(24))
        return self.issued[-1]

    def denied(self, token, url=None):
        try:
            self.call("requests", token, url)
        except AssertionError as error:
            return "denied" in str(error)
        return False

    def kept_secret(self):
        """No table and no log holds a token."""
        dump = subprocess.check_output(
            ["docker", "exec", self.pool.database, "pg_dump", "-U", "postgres", "-a"],
            text=True,
        )
        logs = [path.read_text() for path in self.pool.out.glob("*.log")]
        for token in self.issued:
            assert all(token not in text for text in [dump, *logs])


class Load:
    """Requests without a pause, at every Control in turn. None of them may be refused."""

    def __init__(self, pool, urls):
        self.pool, self.urls = pool, urls
        self.token = pool.tokens["requester"]
        self.accepted, self.failed, self.slowest = [], [], 0
        self.over = threading.Event()
        self.thread = threading.Thread(target=self.run, daemon=True)
        self.thread.start()

    def run(self):
        n = 0
        while not self.over.wait(0.05):
            n += 1
            params = dict(
                self.pool.scope,
                input={"title": f"steps {n % 3 + 1}"},
                request_key=uuid.uuid4().hex,
            )
            started = time.monotonic()
            try:
                made = post(
                    self.urls[n % len(self.urls)],
                    self.token,
                    "/rpc",
                    {"method": "service.submit", "params": params},
                )
                self.accepted.append(made["result"]["request_id"])
            except (AssertionError, OSError) as error:
                self.failed.append(repr(error))
            self.slowest = max(self.slowest, time.monotonic() - started)

    def goes_on(self):
        """New requests are accepted and finished after this moment."""
        before = len(self.accepted)
        until(lambda: self.failed or len(self.accepted) > before + 3)
        assert not self.failed, self.failed
        assert self.pool.settled(self.accepted[-1])["status"] == "completed"

    def end(self):
        self.over.set()
        self.thread.join()
        assert not self.failed, self.failed
        for rid in self.accepted:
            assert self.pool.settled(rid, 120)["status"] == "completed"


def signed(pool, source, name):
    target = pool.root / f"{name}.zip"
    command = ["node", "--input-type=module", "-e", SIGN, source, target, name]
    public = subprocess.check_output(command, cwd=ROOT, text=True).strip()
    key = {"key_id": name, "publisher": "isolated", "public_key": public, "added_at": 1}
    return target.read_bytes(), key


def distribute(releases, archive):
    found = hashlib.sha256(archive).hexdigest()
    content = base64.b64encode(archive).decode()
    releases.manage("distribute", package_digest=found, content_base64=content)
    return found


def online(args):
    """AH-14: concurrency, a publisher key and a token change under load, and nothing stops."""
    with managed(args, parallel_requests=4) as (pool, releases):
        rules = Rules(pool)
        pool.start("control")
        urls = [pool.url]
        pool.start("control")
        urls.append(pool.url)
        pool.start("runtime")
        pool.start("runtime")
        releases.first(nodes=2)
        load = Load(pool, urls)
        until(lambda: len(load.accepted) > 3)
        first = rules.show()["revision"]

        def limit(value, url):
            done = rules.update(url=url, change={"set": {"concurrency": value}})
            assert done["status"] == "applied", done
            for one in urls:
                limits = rules.call("health", url=one)["limits"]
                assert limits["concurrency"] == value, limits
            load.goes_on()

        limit(2, urls[0])
        limit(7, urls[1])
        # A package of a new publisher runs only once two administrators trust it.
        archive, key = signed(pool, pool.root / "corrected.zip", "successor")
        releases.refused(
            "untrusted_release",
            "distribute",
            package_digest=hashlib.sha256(archive).hexdigest(),
            content_base64=base64.b64encode(archive).decode(),
        )
        asked = rules.update(change={"publisher_keys": {"add": [key]}})
        assert asked["status"] == "proposed", asked
        assert rules.show()["publisher_keys"] == pool.cfg["trusted_keys"]
        assert rules.show()["proposals"][0]["proposal"] == asked["proposal"]
        rules.refused("second_administrator_required", confirm=asked["proposal"])
        rules.update(rules.second, urls[0], confirm=asked["proposal"])
        package = distribute(releases, archive)
        fresh = releases.stage("successor", package_digest=package)
        releases.ready(fresh, 2)
        releases.promote(fresh)
        load.goes_on()
        made = pool.rpc("get", request_id=load.accepted[-1])
        assert made["digest"] == package, made
        # The next token first, then the callers move, then the old one goes.
        old, new = pool.tokens["requester"], rules.token()
        person = {"digest": digest(new), "principal": "requester", "role": "requester"}
        rules.update(change={"credentials": {"add": [person]}})
        load.token = new
        load.goes_on()
        assert not rules.denied(old, urls[0]) and not rules.denied(new, urls[1])
        pool.tokens["requester"] = new
        time.sleep(0.5)
        rules.update(url=urls[0], change={"credentials": {"withdraw": [digest(old)]}})
        assert all(rules.denied(old, url) for url in urls)
        load.goes_on()
        load.end()
        shown = rules.show()
        history = shown["history"]
        assert [row["revision"] for row in history] == list(
            range(shown["revision"], 0, -1)
        )
        assert shown["revision"] == first + 5
        assert all(row["by"] and row["reason"] and row["at"] for row in history)
        trusted = history[2]
        assert (trusted["by"], trusted["confirmed_by"]) == ("admin", "deputy")
        assert trusted["after"]["publisher_keys"] == [key]
        assert history[3]["before"] == {"concurrency": 2}
        assert history[3]["after"] == {"concurrency": 7}
        assert not rules.call("health")["differing"]
        rules.kept_secret()
        print(
            f"{len(load.accepted)} requests, none refused, slowest {load.slowest:.2f}s",
            flush=True,
        )
        # The key of the first publisher goes. What it signed ends like a revoked package.
        rules.update(change={"publisher_keys": {"withdraw": ["fixture"]}})
        assert pool.settled(pool.submit("plain"))["status"] == "completed"
        original = pool.root / "corrected.zip"
        releases.refused(
            "release_revoked",
            "distribute",
            package_digest=hashlib.sha256(original.read_bytes()).hexdigest(),
            content_base64=base64.b64encode(original.read_bytes()).decode(),
        )


def conf(pool, proc):
    return pool.root / f"{proc.role}-{proc.args[-1]}" / "cluster.json"


@contextlib.contextmanager
def edited(pool, proc, **fields):
    """The file of one process, changed while it runs."""
    path = conf(pool, proc)
    before = path.read_text()
    path.write_text(json.dumps(dict(json.loads(before), **fields)))
    yield
    path.write_text(before)


def ask(url, path):
    try:
        with urllib.request.urlopen(url + path, timeout=5) as answer:
            return answer.status, json.loads(answer.read() or b"null")
    except urllib.error.HTTPError as error:
        return error.code, json.loads(error.read() or b"null")


def named(rules, url):
    """Who differs in what, as another Control knows it."""
    health = rules.call("health", url=url)
    differing = health["differing"]
    assert bool(differing) == ("configuration_differs" in health["alerts"]), health
    return {(row["role"], *row["fields"]) for row in differing}


def drift(args):
    """AC-11: a Control or Runtime whose file contradicts the others stops, alone, and returns."""
    with scene(args, agents={}) as pool:
        rules = Rules(pool)
        pool.start("control")
        good = pool.url
        other = pool.start("control")
        bad = pool.url
        first = pool.start("runtime")
        pool.url = good

        def works():
            assert pool.settled(pool.submit("plain"))["status"] == "completed"

        def stopped(fields):
            code, body = ask(bad, "/ready")
            return code == 503 and body["differs"][0]["fields"] == fields and body

        works()
        # A value that changed online leaves the files behind, and nobody minds.
        rules.update(change={"set": {"queue_limit": 500, "stall_ms": 60000}})
        rules.update(change={"set": {"queue_limit": 400}})
        # From here on the tokens are the same everywhere.
        person = {"digest": digest(rules.token()), "principal": "admin", "role": "admin"}
        rules.update(change={"credentials": {"add": [person]}})
        with edited(pool, other, queue_limit=500):
            time.sleep(SECONDS + 1)
            assert ask(bad, "/ready")[0] == 200 and not named(rules, good)
        for fields in (
            {"queue_limit": 7},
            {"locality_ms": 5},
            {"tokens": {secrets.token_hex(24): {"principal": "x", "role": "admin"}}},
        ):
            [field] = fields
            with edited(pool, other, **fields):
                until(lambda: stopped([field]), 10)
                code, body = ask(bad, "/health")
                assert (code, body["reason"]) == (503, "configuration_differs"), body
                assert body["fields"] == [field], body
                try:
                    pool.url = bad
                    pool.submit("nowhere")
                except AssertionError as error:
                    assert "service_unavailable" in str(error), error
                else:
                    raise AssertionError("a Control that differs accepted a request")
                finally:
                    pool.url = good
                until(lambda: named(rules, good) == {("control", field)}, 10)
                # It still says itself what is wrong.
                assert named(rules, bad) == {("control", field)}
                works()
            until(lambda: ask(bad, "/ready")[0] == 200, 10)
            until(lambda: not named(rules, good), 10)
        # A Runtime ends the step it is in, gives the request back, and claims nothing more.
        rid = pool.submit("steps 400")
        until(lambda: pool.row(rid)["status"] == "running")
        holder = pool.row(rid)["node"]
        with edited(pool, first, limits={"service": {"running": 9}}):
            until(lambda: pool.row(rid)["status"] == "queued", 15)
            until(lambda: named(rules, good) == {("runtime", "limits")}, 10)
            waiting = pool.submit("plain")
            time.sleep(2)

            # The policy check and the node report have independent 3 s clocks.
            # Neither request may run while the node report catches up.
            def isolated():
                for key in (rid, waiting):
                    assert pool.rpc("get", request_id=key)["status"] == "queued"
                health = rules.call("health")
                [node] = health["runtimes"]
                if node["usable"]:
                    return False
                assert node["code"] == "configuration_differs", node
                assert "no_usable_node" in health["alerts"], health["alerts"]
                return True

            until(isolated, 10)
            pool.start("runtime")
            assert pool.settled(rid)["status"] == "completed"
            assert pool.settled(waiting)["status"] == "completed"
            assert pool.row(rid)["node"] != holder
        until(lambda: not named(rules, good), 10)
        # One that starts with a wrong file waits, and works as soon as the file is right.
        pool.cfg["stall_ms"] = 77777
        late = pool.start("runtime")
        until(lambda: named(rules, good) == {("runtime", "stall_ms")}, 15)
        assert late.poll() is None
        path = conf(pool, late)
        path.write_text(json.dumps(dict(json.loads(path.read_text()), stall_ms=60000)))
        until(lambda: not named(rules, good), 15)


def rights(args):
    """Who may decide what, one winner, one receipt, and a withdrawn token that stops at once."""
    with scene(args) as pool:
        rules = Rules(pool)
        pool.start("control")
        urls = [pool.url]
        pool.start("control")
        urls.append(pool.url)
        assert rules.show()["credentials_from"] == "file"
        rid = pool.submit("plain")
        # Two administrators change the same revision. One of them wins.
        revision = rules.show()["revision"]

        def race(side):
            try:
                change = {"set": {"queue_limit": 100 + side}}
                return rules.update(None, urls[side], revision, change=change)
            except AssertionError as error:
                return str(error)

        with ThreadPoolExecutor(2) as both:
            answers = list(both.map(race, (0, 1)))
        won = [a for a in answers if isinstance(a, dict)]
        assert len(won) == 1, answers
        assert '"stale"' in next(a for a in answers if isinstance(a, str)), answers
        # A repeated command gets its first receipt, whatever happened since.
        command = uuid.uuid4().hex
        repeat = dict(command=command, change={"set": {"retry_limit": 3}})
        revision = rules.show()["revision"]
        receipt = rules.update(revision=revision, **repeat)
        rules.update(change={"set": {"retry_limit": 4}})
        assert rules.update(None, urls[0], revision, **repeat) == receipt
        rules.refused(
            "idempotency_conflict",
            revision=revision,
            command=command,
            change={"set": {"retry_limit": 5}},
        )
        for reason, change in {
            "invalid_change": {"set": {"concurrency": 0}},
            "nothing_to_change": {"set": {"retry_limit": 4}},
            "unsigned_deployment": {"publisher_keys": {"withdraw": ["x"]}},
            "unknown_credential": {"credentials": {"withdraw": ["0" * 64]}},
        }.items():
            rules.refused(reason, change=change)
        secret = pool.tokens["admin"]
        rules.refused("invalid_credential", change={"credentials": {"withdraw": [secret]}})
        # A new person takes two administrators, and the one who asked cannot confirm.
        guest = rules.token()
        person = {"digest": digest(guest), "principal": "guest", "role": "requester"}
        asked = rules.update(change={"credentials": {"add": [person]}})
        assert asked["status"] == "proposed" and rules.denied(guest)
        rules.refused("second_administrator_required", confirm=asked["proposal"])
        rules.update(rules.second, confirm=asked["proposal"])
        assert not rules.denied(guest, urls[0])
        assert rules.show()["credentials_from"] == "store"
        rules.refused("unknown_proposal", confirm=asked["proposal"])
        # An open feed of a token ends within three seconds after the token was withdrawn.
        spare = rules.token()
        person = {"digest": digest(spare), "principal": "requester", "role": "requester"}
        rules.update(change={"credentials": {"add": [person]}})
        query = "&".join(f"{k}={v}" for k, v in pool.scope.items())
        ended = []

        def follow(path):
            request = urllib.request.Request(
                urls[0] + path, headers={"Authorization": "Bearer " + spare}
            )
            try:
                with urllib.request.urlopen(request, timeout=40) as stream:
                    answer = stream.read().decode()
            except urllib.error.HTTPError as error:
                answer = error.read().decode()
            ended.append((time.monotonic(), answer))

        cursor = 0
        while True:
            page = ask_feed(urls[0], spare, query, cursor)
            if page["next_cursor"] == cursor:
                break
            cursor = page["next_cursor"]
        feeds = [
            f"/service/feed?{query}&cursor={cursor}&wait=30",
            f"/service/events?{query}&request_id={rid}&cursor=1",
        ]
        threads = [threading.Thread(target=follow, args=(path,)) for path in feeds]
        for thread in threads:
            thread.start()
        time.sleep(1)
        assert not ended, ended
        withdrawn = time.monotonic()
        change = {"credentials": {"withdraw": [digest(spare)]}}
        rules.update(url=urls[1], change=change)
        assert rules.denied(spare, urls[0]) and rules.denied(spare, urls[1])
        for thread in threads:
            thread.join()
        took = max(at for at, _ in ended) - withdrawn
        assert took < SECONDS, ended
        # A stream only ends. The feed says why.
        assert any("denied" in text for _, text in ended), ended
        rules.refused("credential_known", change={"credentials": {"add": [person]}})
        # The last administrator stays.
        deputy = {"credentials": {"withdraw": [digest(rules.second)]}}
        rules.update(change=deputy)
        last = {"credentials": {"withdraw": [digest(pool.tokens["admin"])]}}
        rules.refused("last_administrator", change=last)
        # With one administrator left nobody can give a new right online.
        other = {"digest": digest(rules.token()), "principal": "new", "role": "admin"}
        rules.refused(
            "second_administrator_required", change={"credentials": {"add": [other]}}
        )
        # The files still name the withdrawn token. That is no contradiction, now or at a start.
        time.sleep(SECONDS + 1)
        pool.start("control")
        assert rules.denied(rules.second)
        assert not rules.call("health")["differing"]
        rules.kept_secret()
        print(f"open feeds ended after {took:.2f}s", flush=True)


def ask_feed(url, token, query, cursor):
    request = urllib.request.Request(
        f"{url}/service/feed?{query}&cursor={cursor}",
        headers={"Authorization": "Bearer " + token},
    )
    with urllib.request.urlopen(request, timeout=20) as answer:
        return json.load(answer)


def limits(args):
    """Fewer places stop nobody who works, and a request keeps the budget it was accepted with."""
    settings = {"concurrency": 3, "parallel_requests": 4, "retry_limit": 2}
    with scene(args, limits={"service": {"queue": 6}}, **settings) as pool:
        rules = Rules(pool)
        pool.start("control")
        pool.start("runtime")
        busy = [pool.submit("slow 4000") for _ in range(3)]
        until(lambda: all(pool.row(rid)["status"] == "running" for rid in busy))
        rules.update(change={"set": {"concurrency": 1, "retry_limit": 0}})
        waiting = pool.submit("slow 300")
        later = [pool.settled(rid) for rid in busy]
        assert all(r["status"] == "completed" for r in later), later
        starts = [
            sum(e["type"] == "request.started" for e in pool.timeline(rid))
            for rid in busy
        ]
        assert starts == [1, 1, 1], starts
        assert pool.settled(waiting)["status"] == "completed"
        # Accepted with two repeats before the change, and with none after it.
        assert pool.row(busy[0])["allowance"]["retry_limit"] == 2
        assert pool.row(waiting)["allowance"]["retry_limit"] == 0
        rules.update(change={"set": {"limits": {"service": {"queue": 1}}}})
        held = pool.submit("slow 3000")
        try:
            pool.submit("one too many")
        except AssertionError as error:
            assert "group_limit" in str(error), error
        else:
            raise AssertionError("the new limit does not count")
        rules.update(change={"set": {"limits": None}})
        more = pool.submit("plain")
        assert pool.settled(held)["status"] == pool.settled(more)["status"] == "completed"
        # The file still has the first limits, and a Control starts with it.
        pool.start("control")
        assert rules.show()["values"]["limits"] is None


def offline(args):
    """One administrator alone gives new rights with the account that owns the tables."""
    with scene(args) as pool:
        pool.start("control")
        rules = Rules(pool)
        pool.fresh = False
        wrong = pool.root / "adopt.json"
        wrong.touch(mode=0o600)

        def adopt(**fields):
            wrong.write_text(json.dumps(dict(pool.cfg, **fields)))
            command = [pool.host, "--role", "migrate", "--adopt-policy"]
            return subprocess.run(
                [*command, "--reason", "new administrator"],
                env={"DEVDESK_CLUSTER_CONFIG": str(wrong), "PATH": "/usr/bin:/bin"},
                capture_output=True,
                text=True,
            )

        profile = pool.root / "ops.json"
        profile.touch(mode=0o600)
        old, fresh = pool.tokens["admin"], pool.root / "admin.token"

        def tool(action, *options):
            """`policy.py`, as an administrator uses it."""
            known = {"endpoint": pool.url, "token": pool.tokens["admin"]}
            profile.write_text(json.dumps(dict(known, scope=pool.scope)))
            command = [sys.executable, ROOT / "scripts/domain/policy.py", profile, action]
            return json.loads(subprocess.check_output([*command, *options], text=True))

        def because():
            return ["--reason", "rotation", "--revision", str(tool("show")["revision"])]

        person = ["--principal", "admin", "--role", "admin", "--token-file", fresh]
        once = [*because(), *person, "--command", "rotation-1"]
        assert tool("issue", *once) == tool("issue", *once)
        assert fresh.stat().st_mode & 0o777 == 0o600
        rules.issued.append(fresh.read_text())
        pool.tokens["admin"] = fresh.read_text()
        assert tool("withdraw-token", *because(), "--digest", digest(old))
        assert rules.denied(old)
        assert tool("set", *because(), "concurrency=5", 'limits={"service":{"queue":9}}')
        assert rules.show()["values"]["concurrency"] == 5
        assert rules.denied(rules.second)
        done = adopt(queue_limit=9)
        assert done.returncode == 0, done.stderr
        assert set(json.loads(done.stdout)["fields"]) == {"tokens", "queue_limit"}
        assert not rules.denied(rules.second)
        shown = rules.show()
        assert shown["values"]["queue_limit"] == 9
        assert shown["history"][0]["offline"] and shown["history"][0]["by"] == "postgres"
        assert "nothing_to_change" in adopt(queue_limit=9).stderr
        assert "locality_ms" in adopt(locality_ms=5).stderr
        rules.kept_secret()


def adapter(args):
    """An Adapter that differs sends nothing. The order goes on when its file is right again."""
    with saga.deployment(args, saga.patient, saga.unhurried()) as pool:
        pool.reset()
        proc = pool.adapters.pop()
        stop(proc)
        [proc] = pool.adapters
        order = saga.Order(pool)
        order.approve("reserve")
        order.wait()
        with edited(pool, proc, stall_ms=77777):

            def differs():
                rows = pool.rpc("health", "admin")["differing"]
                return [(row["role"], row["fields"]) for row in rows]

            until(lambda: differs() == [("adapter", ["stall_ms"])], 10)
            order.approve("charge")
            time.sleep(3)
            paid = "select count(*) from postings where action='charge'"
            assert saga.db(pool, "bank", paid) == [(0,)]
        until(lambda: saga.db(pool, "bank", paid) == [(1,)], 20)
        until(lambda: not differs(), 10)


if __name__ == "__main__":
    main(
        __doc__,
        {
            "online": online,
            "drift": drift,
            "rights": rights,
            "limits": limits,
            "offline": offline,
            "adapter": adapter,
        },
    )
