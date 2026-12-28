"""AH-13: several services in one process. One that is broken, slow or wrong stops only itself."""

import contextlib
import copy
import json
import socket
import socketserver
import subprocess
import threading
import time
import urllib.error
import uuid
from urllib.request import Request, urlopen

import runtime_saga as saga
from domain_runtime import infrastructure, until
from runtime_pool import Pool, stop
from runtime_scenes import copy as relay
from runtime_scenes import main, scene

APPLICATIONS = """SELECT count(*) FROM pg_stat_activity
    WHERE backend_type='client backend' AND pid<>pg_backend_pid()"""


class Door:
    """The address of a database that a test can take away and give back."""

    def __init__(self, dsn):
        self.target = int(dsn.rsplit(":", 1)[1].split("/")[0])
        self.server = None
        self.port = 0
        self.pairs = []
        self.open()
        self.dsn = dsn.replace(f":{self.target}/", f":{self.port}/")

    def open(self):
        door = self

        class Pass(socketserver.BaseRequestHandler):
            def handle(self):
                with contextlib.suppress(OSError):
                    with socket.create_connection(("127.0.0.1", door.target)) as back:
                        for end in (self.request, back):
                            end.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                        door.pairs.append((self.request, back))
                        other = threading.Thread(
                            target=relay, args=(back, self.request)
                        )
                        other.start()
                        relay(self.request, back)
                        other.join()

        class Server(socketserver.ThreadingTCPServer):
            daemon_threads = True
            allow_reuse_address = True

        self.server = Server(("127.0.0.1", self.port), Pass)
        self.port = self.server.server_address[1]
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self):
        self.server.shutdown()
        self.server.server_close()
        for pair in self.pairs:
            for end in pair:
                with contextlib.suppress(OSError):
                    end.shutdown(socket.SHUT_RDWR)
        self.pairs.clear()


class Directory:
    """One Control port and one Runtime process for several services."""

    def __init__(self, main, others):
        self.main, self.others = main, others
        self.everybody = {"": main, **others}

    def file(self, name, body):
        path = self.main.root / f"{name}-{uuid.uuid4().hex}.json"
        path.touch(mode=0o600)
        path.write_text(json.dumps(body))
        return str(path)

    def started(self, role):
        """The members as `role` reads them. A Control creates the scope of a new one."""
        hidden = () if role == "control" else ("tokens",)
        return [
            self.file(
                name,
                {k: v for k, v in pool.cfg.items() if k not in hidden}
                | {"bootstrap": role == "control"},
            )
            for name, pool in self.others.items()
        ]

    def start(self, role):
        """Every member calls the same port from now on."""
        files = self.started(role)
        cfg = dict(self.main.cfg)
        if role == "control":
            self.main.cfg["catalog"] = dict(zip(self.others, files, strict=True))
        else:
            self.main.cfg["runtime_pool"] = files
        ready = self.main if role == "control" else None
        try:
            process = self.launch(role, ready)
        finally:
            self.main.cfg = cfg
        for name, pool in self.others.items():
            pool.url = f"{self.main.url}/services/{name}"
        return process

    def launch(self, role, ready):
        # The first deployment may be the one whose database is away.
        if ready is None:
            return self.main.start(role)
        waits = self.main.start
        process = {}

        def begin():
            with contextlib.suppress(AssertionError):
                process["it"] = waits(role)

        worker = threading.Thread(target=begin)
        worker.start()
        until(lambda: self.main.processes and self.main.processes[-1].role == role)
        worker.join(timeout=30 if not getattr(self, "headless", False) else 0.5)
        return process.get("it") or self.main.processes[-1]


@contextlib.contextmanager
def directory(args, names, **settings):
    """The main deployment lives in one database and `away` in another, behind a door."""
    with (
        scene(args, **settings) as pool,
        contextlib.ExitStack() as stack,
    ):
        remote = pool.root / "remote"
        remote.mkdir()
        _, second = stack.enter_context(infrastructure(remote))
        door = Door(second["database"])
        stack.callback(door.close)
        others = {name: member(stack, pool, args, name) for name in names}
        if "away" in others:
            others["away"].cfg.update(second, database=door.dsn)
        yield Directory(pool, others), door


def member(stack, pool, args, name):
    home = pool.root / name
    home.mkdir()
    keep = ("database", "bucket", "access", "secret")
    one = stack.enter_context(Pool(home, {k: pool.cfg[k] for k in keep}, args))
    same = ("digest", "packages", "stop_drain_ms", "stop_grace_ms")
    one.cfg.update({k: pool.cfg[k] for k in same if k in pool.cfg}, project_id=name)
    one.scope["project_id"] = name
    one.cfg["stop_drain_ms"] = 300
    return one


def work(pool, title="plain", seconds=20):
    """A request from its submission to its end, and how long that took."""
    start = time.monotonic()
    rid = pool.rpc("submit", input={"title": title}, request_key=uuid.uuid4().hex)[
        "request_id"
    ]
    until(
        lambda: pool.rpc("get", request_id=rid)["status"] == "completed",
        seconds,
    )
    return time.monotonic() - start


def get(url, token=None):
    """Status, headers and body, also of a refusal."""
    headers = {"Authorization": f"Bearer {token}"} if token else {}
    try:
        with urlopen(Request(url, headers=headers), timeout=5) as answer:
            raw = answer.read()
            return answer.status, answer.headers, json.loads(raw) if raw else None
    except urllib.error.HTTPError as error:
        raw = error.read()
        return error.code, error.headers, json.loads(raw) if raw else None


def call(pool, method="get", role="requester", request_id="x", **extra):
    params = dict(pool.scope, request_id=request_id, **extra)
    body = {"method": "service." + method, "params": params}
    asked = Request(
        pool.url + "/rpc",
        data=json.dumps(body).encode(),
        headers={
            "Content-Type": "application/json",
            "Authorization": f"Bearer {pool.tokens[role]}",
        },
    )
    try:
        with urlopen(asked, timeout=10) as answer:
            return answer.status, answer.headers, json.load(answer)
    except urllib.error.HTTPError as error:
        return error.code, error.headers, json.load(error)


def missing(where, name, reason):
    """How a member that is away shows itself, while the others work."""
    away = where.others[name]
    status, _, body = get(away.url + "/health")
    assert status == 503 and body["reason"] == reason, (status, body)
    status, headers, body = call(away)
    data = body["error"]["data"]
    assert status == 503 and data["retryable"] is True, (status, body)
    assert headers["Retry-After"], headers
    told = where.main.rpc("health", "admin")
    assert "service_unavailable" in told["alerts"], told["alerts"]
    assert [(row["alias"], row["reason"]) for row in told["unavailable_services"]] == [
        (name, reason)
    ]
    status, _, body = get(where.main.url + "/ready")
    count = len(where.everybody)
    assert (status, body) == (200, {"services": count, "available": count - 1}), body
    _, _, listed = get(where.main.url + "/catalog", away.tokens["requester"])
    assert [row.get("unavailable") for row in listed["services"]] == [reason], listed


def down(args):
    """The database of one service is away while Control and Runtime start again, and later."""
    with directory(args, ("near", "away")) as (where, door):
        control = where.start("control")
        runtime = where.start("runtime")
        for pool in where.everybody.values():
            work(pool)
        for process in (runtime, control):
            stop(process)
        door.close()
        begun = time.monotonic()
        control = where.start("control")
        runtime = where.start("runtime")
        print(f"started in {time.monotonic() - begun:.1f}s", flush=True)
        near, away = where.others["near"], where.others["away"]
        # The first request after a start waits for the handlers to come up, whoever is away.
        work(near)
        slowest = max(work(pool) for pool in (where.main, near) for _ in range(5))
        missing(where, "away", "runtime_storage")
        print(f"slowest request beside a missing database {slowest:.1f}s", flush=True)
        assert slowest < 3, slowest
        # It joins by itself, in both processes.
        door.open()
        begun = time.monotonic()
        until(lambda: get(away.url + "/health")[0] == 200, 30)
        work(away)
        print(f"joined after {time.monotonic() - begun:.1f}s", flush=True)
        # The same while everything runs.
        door.close()
        slowest = max(work(pool) for pool in (where.main, near) for _ in range(5))
        until(lambda: get(away.url + "/health")[0] == 503, 10)
        missing(where, "away", "runtime_storage")
        assert slowest < 3, slowest
        door.open()
        until(lambda: get(away.url + "/health")[0] == 200, 30)
        work(away)
        assert control.poll() is None and runtime.poll() is None
        assert get(where.main.url + "/ready")[2]["available"] == 3


def back(args):
    """Once a service says that its database is there again, the next call succeeds."""
    with directory(args, ("away",)) as (where, door):
        control = where.start("control")
        runtime = where.start("runtime")
        away = where.others["away"]
        work(away)
        refused = {}
        for turn in range(12):
            # Some connections are at rest when they break, others are asked for in vain.
            door.close()
            if turn % 2:
                until(lambda: get(away.url + "/health")[0] == 503, 10)
                call(away)
            door.open()
            while get(away.url + "/health")[0] != 200:
                time.sleep(0.005)
            for _ in range(4):
                status, _, body = call(away)
                if status == 503:
                    refused[turn] = body["error"]["data"]["code"]
        assert not refused, refused
        work(away)
        assert control.poll() is None and runtime.poll() is None


def main_down(args):
    """The deployment of the process itself is no exception."""
    with directory(args, ("near", "away")) as (where, door):
        for pool in where.everybody.values():
            pool.start("control")
        for pool in where.others.values():
            stop(pool.processes[-1])
        stop(where.main.processes[-1])
        # `away` becomes the main deployment of the processes.
        turned = Directory(
            where.others["away"], {"near": where.others["near"], "far": where.main}
        )
        turned.headless = True
        door.close()
        control = turned.start("control")
        near = where.others["near"]
        until(lambda: get(near.url + "/health")[0] == 200, 30)
        runtime = turned.start("runtime")
        work(near)
        work(where.main)
        assert get(turned.main.url + "/health")[0] == 503
        assert get(turned.main.url + "/ready")[2] == {"services": 3, "available": 2}
        door.open()
        until(lambda: get(turned.main.url + "/health")[0] == 200, 30)
        work(turned.main)
        assert control.poll() is None and runtime.poll() is None


def log(where, process):
    label = f"{process.role}-{process.args[-1]}.log"
    return (where.main.out / label).read_text()


def wrong(args):
    """What is configured wrongly is refused once and never asked again."""
    names = ("generation", "password", "service", "package", "gone", "near")
    with directory(args, names) as (where, _):
        stop(where.start("control"))
        ends = where.others
        ends["generation"].cfg["generation"] = uuid.uuid4().hex
        login = ends["password"].cfg["database"]
        ends["password"].cfg["database"] = login.replace("postgres:", "nobody:", 1)
        ends["service"].cfg["project_id"] = "elsewhere"
        path = where.main.root / "damaged.zip"
        path.write_bytes(b"no package")
        ends["package"].cfg["packages"] = {ends["package"].cfg["digest"]: str(path)}
        control = where.start("control")
        runtime = where.start("runtime")
        reasons = {}
        for name in names[:4]:
            status, _, body = get(ends[name].url + "/health")
            assert (status, body["status"]) == (503, "refused"), (name, body)
            reasons[name] = body["reason"]
            status, headers, body = call(ends[name])
            data = body["error"]["data"]
            assert (status, data) == (503, {"code": "service_misconfigured"}), body
            assert "Retry-After" not in headers
        print(reasons, flush=True)
        assert reasons["generation"] == "generation_replaced", reasons
        assert reasons["password"] == "database_refused", reasons
        assert reasons["service"] == "scope_mismatch", reasons
        for pool in (where.main, ends["near"], ends["gone"]):
            work(pool)
        time.sleep(3)
        for process in (control, runtime):
            text = log(where, process)
            for name in names[:4]:
                told = [json.loads(line) for line in text.splitlines()]
                told = [r for r in told if r["event"] == "service.refused"]
                assert sum(r["code"] == reasons[name] for r in told) == 1, text
        # The same fault of the main deployment ends the process.
        own = where.main.cfg["generation"]
        where.main.cfg["generation"] = uuid.uuid4().hex
        for role in ("control", "runtime"):
            count = len(where.main.processes)
            where.headless = True
            process = where.start(role)
            assert len(where.main.processes) == count + 1
            assert process.wait(timeout=20) != 0
            assert "generation_replaced" in log(where, process)
        where.main.cfg["generation"] = own


HOLD = """BEGIN; SELECT runtime_enter(scope,generation,true) FROM runtime_authority
    WHERE scope=(SELECT scope FROM runtime_record WHERE kind='meta' AND key='deployment'
    AND body->>0='{}'); SELECT pg_sleep({}); ROLLBACK"""


def slow(args):
    """Somebody holds the whole scope of one service. The others are not slower for it."""
    with directory(args, ("held", "near")) as (where, _):
        where.start("control")
        where.start("runtime")
        for pool in where.everybody.values():
            work(pool)
        free = sorted(work(where.others["near"]) for _ in range(8))
        held = where.others["held"]
        rid = held.rpc(
            "submit", input={"title": "plain"}, request_key=uuid.uuid4().hex
        )["request_id"]
        done = lambda: held.rpc("get", request_id=rid)["status"] == "completed"  # noqa: E731
        until(done)
        holder = threading.Thread(
            target=lambda: where.main.sql(HOLD.format("held", 8)), daemon=True
        )
        # Something is due there all the time, and every attempt has to wait.
        where.main.sql(
            "UPDATE runtime_record SET due=0,body=body||'{\"status\":\"queued\"}'"
            f" WHERE kind='request' AND key='{rid}'"
        )
        holder.start()
        time.sleep(1)
        beside = []
        # Without a notice the Runtime looks there after three seconds at the latest.
        while holder.is_alive():
            beside.append(work(where.others["near"]))
        assert len(beside) > 3, beside
        until(done)
        beside.sort()
        print(
            f"median {free[4]:.2f}s alone, {beside[len(beside) // 2]:.2f}s beside a held "
            f"service, slowest {beside[-1]:.2f}s",
            flush=True,
        )
        assert beside[-1] < free[-1] + 1, beside


def threads(process):
    listed = subprocess.check_output(["ps", "-M", str(process.pid)], text=True)
    return len(listed.splitlines()) - 1


def many(args):
    """What a process needs for many services in one database, and no fixed number of them."""
    parallel = 2
    # Work, renewals, probes and notices, as `connections` is documented. How many of them are open
    # depends on what happens at the same time, never on the number of services.
    limit = 8 + parallel + 2 + 2
    for count in (3, 24, 72):
        names = [f"s{n}" for n in range(count - 1)]
        with directory(args, names, parallel_requests=parallel) as (where, _):
            begun = time.monotonic()
            control = where.start("control")
            before = int(where.main.sql(APPLICATIONS))
            runtime = where.start("runtime")
            chosen = [where.main, where.others["s0"], where.others[names[-1]]]
            for pool in chosen:
                work(pool, seconds=60)
            took = time.monotonic() - begun
            time.sleep(8)
            total = int(where.main.sql(APPLICATIONS))
            print(
                f"{count} services: connections {before} control, {total - before} runtime; "
                f"threads {threads(control)} control, {threads(runtime)} runtime; "
                f"ready after {took:.1f}s",
                flush=True,
            )
            assert before <= limit and total - before <= limit, (count, before, total)


def adapter(args):
    """The adapter of a deployment starts before its database and works when it is there."""
    with saga.deployment(args) as pool:
        pool.reset()
        for process in pool.adapters:
            stop(process)
        door = Door(pool.cfg["database"])
        pool.callback(door.close)
        door.close()
        behind = copy.copy(pool)
        behind.cfg = dict(pool.cfg, database=door.dsn)
        pool.adapters = [saga.adapter(behind)]
        order = saga.Order(pool)
        time.sleep(4)
        assert pool.adapters[0].poll() is None, "the adapter gave up"
        door.open()
        order.approve("reserve")
        # The same while it runs.
        door.close()
        time.sleep(1)
        door.open()
        for action in ("charge", "record", "confirm"):
            order.approve(action)
        assert order.wait("nothing")["op"] == "completed"
        assert pool.adapters[0].poll() is None


CASES = {
    "down": down,
    "back": back,
    "main_down": main_down,
    "wrong": wrong,
    "slow": slow,
    "many": many,
    "adapter": adapter,
}
if __name__ == "__main__":
    main(__doc__, CASES)
