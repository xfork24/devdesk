"""AH-04: connections to the database and to a target that stay open and carry nothing any more,
and what protects them. Every wait ends, and what is not known is asked for."""

import contextlib
import copy
import json
import signal
import socket
import socketserver
import subprocess
import threading
import time
import urllib.error
import uuid
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from urllib.request import Request, urlopen

import runtime_saga as saga
from domain_runtime import until
from runtime_members import get
from runtime_pool import stop, works
from runtime_saga import certificates
from runtime_scenes import main, scene

# What the client itself allows, see `connections.rs`: a statement or a commit without any answer,
# and a new connection. A busy machine adds a little.
SILENT, SPARE = 8, 6
# The deployment has the database ask a resting caller after ten seconds, then three times five
# seconds apart (`forgets`). After that it closes the connection.
FORGOTTEN = 25


class Line:
    """One address behind another. `freeze` lets every packet disappear while both ends keep
    their sockets, as a router does that was switched off. What was open then stays dead."""

    def __init__(self, target, host="127.0.0.1"):
        self.target = target
        self.dark = False
        # Seconds that every packet takes longer.
        self.delay = 0
        self.dead = set()
        # Since when a pair is dead.
        self.since = {}
        self.pairs = []
        # From when to when nothing went through.
        self.darkness = []
        # Lets a transaction that names this text reach the database, but not its answer.
        self.lose, self.lost = None, []
        self.count = 0
        line = self

        class Pass(socketserver.BaseRequestHandler):
            def handle(self):
                line.carry(self.request)

        class Server(socketserver.ThreadingTCPServer):
            daemon_threads = True
            allow_reuse_address = True

        self.server = Server((host, 0), Pass)
        self.port = self.server.server_address[1]
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def through(self, address):
        """The same address by way of this line."""
        return address.replace(f":{self.target}/", f":{self.port}/")

    def freeze(self):
        self.dark = True
        self.darkness.append([time.monotonic(), None])
        for pair in list(self.pairs):
            self.kill(pair)

    def thaw(self):
        if self.dark:
            self.darkness[-1][1] = time.monotonic()
        self.dark = False

    def silent(self, since):
        """Whether a caller may have met a dead connection. After the line is back, one that was
        open before stays dead until the caller gives it up."""
        return any(end is None or end + SILENT > since for _, end in self.darkness)

    def kill(self, pair):
        self.dead.add(id(pair))
        self.since.setdefault(id(pair), time.monotonic())

    def forget(self):
        """Ends the far side of what is dead for long. This line is alive and answers the keepalive
        of the database, which would otherwise find out by itself."""
        late = time.monotonic() - FORGOTTEN
        for pair in list(self.pairs):
            if self.since.get(id(pair), late + 1) <= late:
                with contextlib.suppress(OSError):
                    pair[1].shutdown(socket.SHUT_RDWR)

    def cut(self):
        """Ends what is open at once. A new connection goes through."""
        for pair in list(self.pairs):
            for end in pair:
                with contextlib.suppress(OSError):
                    end.shutdown(socket.SHUT_RDWR)

    def close(self):
        self.server.shutdown()
        self.server.server_close()
        for pair in self.pairs:
            for end in pair:
                with contextlib.suppress(OSError):
                    end.shutdown(socket.SHUT_RDWR)

    def carry(self, front):
        with contextlib.suppress(OSError):
            back = socket.create_connection(("127.0.0.1", self.target))
            pair = (front, back)
            self.pairs.append(pair)
            self.count += 1
            if self.dark:
                self.kill(pair)
            for end in pair:
                end.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            other = threading.Thread(
                target=self.copy, args=(pair, back, front, False), daemon=True
            )
            other.start()
            try:
                self.copy(pair, front, back, True)
                other.join()
            finally:
                # Kept open, thousands of ended connections use up the file descriptors.
                self.pairs.remove(pair)
                self.dead.discard(id(pair))
                self.since.pop(id(pair), None)
                back.close()

    def copy(self, pair, source, target, asks):
        named = False
        with contextlib.suppress(OSError):
            while data := source.recv(65536):
                if id(pair) in self.dead:
                    continue
                if self.delay:
                    time.sleep(self.delay)
                if asks and self.lose:
                    named = named or self.lose in data
                    if named and b"COMMIT\0" in data:
                        self.lose = None
                        self.kill(pair)
                        self.lost.append(time.monotonic())
                        target.sendall(data)
                        continue
                if asks and b"COMMIT\0" in data:
                    named = False
                target.sendall(data)
        if id(pair) not in self.dead:
            with contextlib.suppress(OSError):
                target.shutdown(socket.SHUT_WR)


SESSIONS = "SELECT count(*) FROM pg_stat_activity WHERE backend_type='client backend'"


def spared(pool, victim, runtimes):
    """Whether no other Runtime is at work. Docker may need longer to start the replacement than
    the next kill takes to come, and then nothing would be left to compete."""
    return victim in runtimes and not any(works(pool, r) for r in runtimes if r is not victim)


def at(address):
    return int(address.split("@")[-1].split(":")[-1].split("/")[0])


@contextlib.contextmanager
def behind(args, **settings):
    """Control and Runtime each reach the database over a line of their own."""
    with scene(args, **{"lease_ms": 30000, **settings}) as pool:
        plain = pool.cfg["database"]
        lines = {}
        for role in ("control", "runtime"):
            line = lines[role] = Line(at(plain))
            pool.callback(line.close)
            pool.cfg["database"] = line.through(plain)
            pool.start(role)
        pool.cfg["database"] = plain
        yield pool, lines


def timed(ask):
    begun = time.monotonic()
    answer = ask()
    return time.monotonic() - begun, answer


def ask(pool, method, role="requester", **params):
    """Status, headers and body of a call that may be refused, however long it takes."""
    asked = Request(
        pool.url + "/rpc",
        data=json.dumps(
            {"method": "service." + method, "params": dict(pool.scope, **params)}
        ).encode(),
        headers={
            "Content-Type": "application/json",
            "Authorization": f"Bearer {pool.tokens[role]}",
        },
    )
    try:
        with urlopen(asked, timeout=120) as answer:
            return answer.status, answer.headers, json.load(answer)
    except urllib.error.HTTPError as error:
        return error.code, error.headers, json.load(error)


def refused(answer):
    status, headers, body = answer
    assert status == 503 and headers["Retry-After"], (status, body)
    data = body["error"]["data"]
    assert data["retryable"] is True, body
    return data


def waited(process):
    """The kernel's view: how many connections to the database are still open here."""
    listed = subprocess.run(
        ["lsof", "-nP", "-a", "-p", str(process.pid), "-iTCP", "-sTCP:ESTABLISHED"],
        text=True,
        capture_output=True,
        check=False,
    ).stdout
    return len(listed.splitlines()[1:])


def forgets(pool):
    """The database's kernel: after how many seconds of rest it asks whether each caller is still
    there. A caller that was switched off keeps its connection for at least as long."""
    table = subprocess.run(
        ["docker", "exec", pool.database, "cat", "/proc/net/tcp", "/proc/net/tcp6"],
        text=True,
        capture_output=True,
        check=True,
    ).stdout
    rows = [line.split() for line in table.splitlines()]
    # Port 5432, established; `tr:when` is the timer that runs and the hundredths left of it.
    timers = [r[5].split(":") for r in rows if r[1].endswith(":1538") and r[3] == "01"]
    assert timers and all(int(kind, 16) for kind, _ in timers), table
    return max(int(left, 16) for _, left in timers) / 100


def database(args):
    """AH-04: the database stops answering without closing anything. Nobody waits for ever, the
    service says so, and it works again as soon as packets arrive again."""
    with behind(args) as (pool, lines):
        pool.settled(pool.submit("plain"))
        rest = forgets(pool)
        assert rest <= 10, f"the database keeps the connection of a lost caller for {rest:.0f}s"
        rid = pool.submit("steps 40")
        until(lambda: pool.row(rid)["step"] > 5)
        for line in lines.values():
            line.freeze()
        found, _ = timed(lambda: until(lambda: get(pool.url + "/health")[0] == 503, 10))
        took, answer = timed(lambda: ask(pool, "get", request_id=rid))
        print(
            f"not ready after {found:.1f}s, a call ends after {took:.1f}s: "
            f"{refused(answer)['code']}",
            flush=True,
        )
        assert took < SILENT + SPARE, took
        # Every connection from before is given up, those at rest too, and none piles up.
        time.sleep(SILENT * 2)
        for line in lines.values():
            line.thaw()
        back, _ = timed(lambda: until(lambda: get(pool.url + "/health")[0] == 200, 60))
        done, row = timed(lambda: pool.settled(rid, 90))
        print(f"ready {back:.1f}s after the return, done {done:.1f}s later", flush=True)
        assert row["status"] == "completed", row
        assert back < SILENT, back
        once(pool, rid)
        assert all(p.poll() is None for p in pool.processes)
        for process in pool.processes:
            assert waited(process) < 20, (process.role, waited(process))


def once(pool, rid):
    """Every event has its own place, and every step was committed one time."""
    events = pool.timeline(rid)
    seqs = [e["seq"] for e in events]
    assert seqs == list(range(1, len(seqs) + 1)), seqs
    steps = [e["step"] for e in events if e["type"] == "request.progress"]
    assert steps == sorted(set(steps)), steps
    assert [e["type"] for e in events].count("request.completed") == 1, events


def losing(line, name, act, times):
    """Runs `act` while the answers to the next commits that name `name` get lost."""
    begun = len(line.lost)
    line.lose = name.encode()
    result = []
    worker = threading.Thread(target=lambda: result.append(act()))
    worker.start()
    while worker.is_alive():
        worker.join(0.02)
        if line.lose is None and len(line.lost) - begun < times:
            line.lose = name.encode()
    line.lose = None
    return result[0], len(line.lost) - begun


def commits(args):
    """AH-04, I5: the database has committed and its answer never comes. Whoever asked reads
    again instead of believing that nothing happened, and nothing happens twice."""
    # Every answer is lost, those to renewals too, so the lease has to outlast all of it.
    with behind(args, lease_ms=120000) as (pool, lines):
        pool.settled(pool.submit("plain"))
        control, runtime = lines["control"], lines["runtime"]
        title = "steps 3 " + uuid.uuid4().hex
        asked = {"input": {"title": title}, "request_key": uuid.uuid4().hex}
        answer, lost = losing(control, title, lambda: ask(pool, "submit", **asked), 1)
        data = refused(answer)
        assert lost == 1 and data["code"] == "commit_unknown", data
        assert data["outcome"] == "unknown", data
        rid = pool.rpc("submit", **asked)["request_id"]
        found = pool.sql(
            "SELECT count(*) FROM runtime_record WHERE kind='request' AND body::text"
            f" LIKE '%{title}%'"
        )
        assert found == "1", found
        row = pool.settled(rid, 60)
        assert row["status"] == "completed", row
        # The worker loses the answer to its claim, to each step and to what it asks afterwards.
        # The marker is only known once the request is there, so it waits for its time first.
        stop(pool.processes[-1])
        rid = pool.submit("steps 3")
        pool.cfg["database"] = runtime.through(pool.cfg["database"])
        pool.start("runtime")
        row, lost = losing(runtime, rid, lambda: pool.settled(rid, 120), 6)
        assert row["status"] == "completed", row
        assert lost >= 4, lost
        once(pool, rid)
        assert not pool.row(rid).get("lease_losses_total"), pool.row(rid)
        print(
            f"{lost} answers lost to the worker, {len(pool.timeline(rid))} events",
            flush=True,
        )
        # A decision of a person.
        held = pool.submit("until " + str(int(time.time() * 1000) + 6000))
        cancel = {"request_id": held, "command_id": uuid.uuid4().hex}
        answer, lost = losing(control, held, lambda: ask(pool, "cancel", **cancel), 1)
        assert lost == 1 and refused(answer)["outcome"] == "unknown"
        first = pool.rpc("cancel", **cancel)
        assert pool.rpc("cancel", **cancel) == first
        assert pool.settled(held)["status"] == "cancelled"


def standby(args):
    """The database keeps every commit waiting for a standby that is gone. What was given up here
    still waits there, so it goes on counting: the database never runs out of connections."""
    limit = 3
    waiting = "SELECT count(*) FROM pg_stat_activity WHERE wait_event='SyncRep'"
    with scene(args, lease_ms=30000, connections=limit) as pool:
        pool.start("control")
        pool.start("runtime")
        rid = pool.submit("steps 30")
        until(lambda: pool.row(rid)["step"] > 3)
        pool.sql("ALTER SYSTEM SET synchronous_standby_names='gone'")
        pool.sql("SELECT pg_reload_conf()")
        asked = [
            {"input": {"title": f"plain {n}"}, "request_key": uuid.uuid4().hex}
            for n in range(12)
        ]
        with ThreadPoolExecutor(12) as many:
            answers = [many.submit(ask, pool, "submit", **one) for one in asked]
            most = 0
            end = time.monotonic() + 40
            while time.monotonic() < end:
                most = max(most, int(pool.sql(waiting)))
                time.sleep(0.5)
            codes = {refused(answer.result())["code"] for answer in answers}
        # Work and renewals of two processes.
        assert 0 < most <= 2 * (limit + 1), most
        assert get(pool.url + "/health")[0] == 503
        pool.sql("ALTER SYSTEM RESET synchronous_standby_names")
        pool.sql("SELECT pg_reload_conf()")
        until(lambda: get(pool.url + "/health")[0] == 200, 30)
        print(
            f"at most {most} commits waited, callers were told {sorted(codes)}",
            flush=True,
        )
        ids = {pool.rpc("submit", **one)["request_id"] for one in asked}
        assert len(ids) == len(asked)
        for one in [rid, *ids]:
            assert pool.settled(one, 90)["status"] == "completed"
        assert (
            pool.sql("SELECT count(*) FROM runtime_record WHERE kind='request'") == "13"
        )
        once(pool, rid)


def adapters(args):
    """The adapter loses the answers to its commits, and a target takes a call and says nothing.
    The money moves once, and what is not known is asked for."""
    with saga.deployment(args, saga.patient, saga.unhurried()) as pool:
        pool.reset()
        for process in pool.adapters:
            stop(process)
        plain = pool.cfg["database"]
        line = Line(at(plain))
        pool.callback(line.close)
        behind = copy.copy(pool)
        behind.cfg = dict(pool.cfg, database=line.through(plain))
        pool.adapters = [saga.adapter(behind)]
        saga.Order.patience = 90
        order = saga.Order(pool, deadline=int(time.time() + 900) * 1000)
        line.lose = order.actor.id.encode()
        for action in ("reserve", "charge"):
            order.approve(action)
            seen = len(line.lost)
            until(lambda: line.lose is None, 60)
            line.lose = order.actor.id.encode()
            order.wait()
            assert seen <= len(line.lost)
        line.lose = None
        # The process is alive and its kernel takes every connection.
        sales = pool.targets["sales"].process
        sales.send_signal(signal.SIGSTOP)
        try:
            order.approve("record")
            took, step = timed(
                lambda: until(
                    lambda: (
                        ((order.snapshot().get("saga_next") or {}).get("trouble") or {})
                        and order.snapshot()["saga_next"]
                    ),
                    60,
                )
            )
        finally:
            sales.send_signal(signal.SIGCONT)
        assert step["trouble"]["code"] == "target_io", step
        order.approve("confirm")
        done = order.result("completed")
        assert (
            done["postings"].count(["charge", 10000])
            + done["postings"].count(("charge", 10000))
            == 1
        ), done["postings"]
        print(
            f"{len(line.lost)} answers lost to the adapter, a silent target is given up "
            f"after {took:.1f}s",
            flush=True,
        )


def secured(pool, tls):
    """The disposable server speaks TLS from now on, and takes nothing else from outside."""
    run = ["docker", "exec", "-i", "-u", "postgres", pool.database, "sh", "-c"]
    for source, name in ((tls["cert"], "server.crt"), (tls["key"], "server.key")):
        subprocess.run(
            [*run, f"umask 077; cat > $PGDATA/{name}"],
            input=Path(source).read_bytes(),
            check=True,
        )
    subprocess.run(
        [*run, "sed -i 's/^host all all all/hostssl all all all/' $PGDATA/pg_hba.conf"],
        check=True,
    )
    pool.sql("ALTER SYSTEM SET ssl=on; SELECT pg_reload_conf()")
    until(lambda: pool.sql("SHOW ssl") == "on")


def outward():
    """An address of this machine that is not the loopback."""
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
        probe.connect(("192.0.2.1", 9))
        return probe.getsockname()[0]


def said(pool, process):
    return (pool.out / f"{process.role}-{process.args[-1]}.log").read_text()


def tls(args):
    """The database proves who it is, or it gets neither the password nor the data. A plain
    connection leaves this machine only if somebody said so."""
    with scene(args) as pool:
        plain = pool.cfg["database"]
        named = plain.replace("@127.0.0.1:", "@localhost:")
        line = Line(at(plain), "0.0.0.0")
        pool.callback(line.close)
        remote = line.through(plain).replace("127.0.0.1", outward())

        def refusal(address, reason):
            pool.cfg["database"] = address
            with contextlib.suppress(AssertionError):
                pool.start("control")
            process = pool.processes[-1]
            until(lambda: reason in said(pool, process), 20)
            stop(process)

        refusal(remote, "plain_database")
        assert pool.sql("SELECT to_regclass('runtime_authority') IS NULL") == "t"
        try:
            pool.migrate(database=remote)
        except subprocess.CalledProcessError:
            pass
        else:
            raise AssertionError("a new database was reached without protection")
        assert pool.migrate(database=remote + "?sslmode=disable")["to"]
        pool.fresh = True
        pool.cfg["database"] = remote + "?sslmode=disable"
        stop(pool.start("control"))
        assert "unencrypted" not in said(pool, pool.processes[-1])
        # A deployment from before these words exist goes on and is told.
        pool.cfg["database"] = remote
        stop(pool.start("control"))
        assert said(pool, pool.processes[-1]).count("unencrypted") == 1

        ours = certificates(pool.root / "ours", "DNS:localhost")
        other = certificates(pool.root / "other", "DNS:localhost")
        root, stranger = (
            str(Path(one["cert"]).parent / "ca.pem") for one in (ours, other)
        )
        checked = "?sslmode=verify-full&sslrootcert="
        refusal(named + checked + root, "the server offers no TLS")
        secured(pool, ours)
        refusal(named + checked + stranger, "database.untrusted")
        refusal(plain + checked + root, "database.untrusted")
        pool.cfg["database"] = named + checked + root
        found = pool.migrate("--status")
        assert found["version"] == found["supported"]
        pool.start("control")
        pool.start("runtime")
        assert pool.settled(pool.submit("steps 3"))["status"] == "completed"
        kinds = pool.sql(
            "SELECT DISTINCT s.ssl,s.version FROM pg_stat_ssl s JOIN pg_stat_activity a"
            " USING(pid) WHERE a.client_addr IS NOT NULL"
        )
        assert kinds == "t|TLSv1.3", kinds


CASES = {
    "database": database,
    "commits": commits,
    "standby": standby,
    "adapters": adapters,
    "tls": tls,
}
if __name__ == "__main__":
    main(__doc__, CASES)
