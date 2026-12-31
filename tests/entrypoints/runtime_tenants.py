"""M4.5: tenants that share a database and processes. What one of them does, or somebody with its
password, tells nothing about another one and takes nothing away from it (AC-15)."""

import base64
import contextlib
import json
import re
import secrets
import socket
import subprocess
import threading
import time
from urllib.parse import urlencode
from urllib.request import Request, urlopen

import runtime_binding
import runtime_retention as retention
import runtime_saga as saga
from domain_runtime import until
from runtime_members import Directory, call, get, member, work
from runtime_operators import events, scrape
from runtime_pictures import picture
from runtime_pool import stop
from runtime_scenes import main, port, scene
from runtime_transactions import balances, target
from runtime_transactions_http import Scene, uid

TRANSFER = {
    "target": "local",
    "currency": "CNY",
    "key_namespace": "register.transfer",
    "idempotent": True,
    "lookup": True,
    "close_attempt": True,
    "atomic": False,
    "compensate": True,
    "result_lookup": False,
    "max_units": 10000,
}
# A busy machine may answer for Docker late, and the node waits for it.
PATIENCE = 120
KEPT = """SELECT md5(string_agg(r::text,'|' ORDER BY scope,kind,key)) FROM runtime_record r
    WHERE kind IN ('request','upload','access')"""


def goods(package, manifest):
    """A service that pays one order after its approval, or does nothing but answer."""
    runtime_binding.package(package, manifest)
    service = manifest["services"][0]
    service.update(min_files=0, max_files=1)
    service["input_schema"].update(
        required=[],
        properties={
            "title": {"type": "string"},
            **service["input_schema"]["properties"],
        },
    )
    with (package / "runtime/worker.mjs").open("a") as worker:
        worker.write("""
const pay = handlers["intake-register.register"];
handlers["intake-register.register"] = (call) => {
  if (!call.input.order)
    return { state: {}, effect: { kind: "complete", files: [], result: { confirmed: true } } };
  if (call.state?.writing)
    return { state: {}, effect: { kind: "complete", files: [call.receipt.file_id], result: call.state.writing } };
  const step = pay(call);
  if (call.input.title && step.effect.kind === "complete")
    return { state: { writing: step.effect.result }, effect: { kind: "file", name: "receipt.txt", content: call.input.title } };
  return step;
};
""")


class Shared(Directory):
    """Only the owner creates a scope. The accounts of the services could not."""

    fresh = False

    def started(self, role):
        hidden = () if role == "control" else ("tokens",)
        return [
            self.file(
                name,
                {k: v for k, v in pool.cfg.items() if k not in hidden}
                | {"bootstrap": role == "control" and self.fresh},
            )
            for name, pool in self.others.items()
        ]


class Tenants:
    """`alpha` and `beta` offer the same service in one database, from the same processes."""

    def __init__(self, pool, beta):
        self.pool = pool
        self.where = Shared(pool, {"beta": beta})
        self.each = {"alpha": pool, "beta": beta}
        self.owner = pool.cfg["database"]
        self.secrets = {}

    def create(self, *names):
        for name in names:
            self.secrets[name] = secrets.token_hex(16)
            self.pool.sql(f"CREATE ROLE {name} LOGIN PASSWORD '{self.secrets[name]}'")

    def url(self, name):
        return f"postgresql://{name}:{self.secrets[name]}@" + self.owner.split("@")[1]

    def start(self, role, account="{tenant}_{role}"):
        """One process for both, which reaches the data of each with its own account."""
        for tenant, pool in self.each.items():
            name = account.format(tenant=tenant, role=role)
            pool.cfg["database"] = self.url(name) if name else self.owner
        try:
            return self.where.start(role)
        finally:
            for pool in self.each.values():
                pool.cfg["database"] = self.owner

    def found(self):
        """The tables and both scopes, which only the owner can create."""
        self.where.fresh = True
        stop(self.start("control", account=""))
        self.where.fresh = False

    def declare(self, *roles):
        """What the operator writes down: one account for each role and tenant."""
        said = {
            f"{tenant}_{role}": {
                "role": role,
                "scopes": [{k: pool.cfg[k] for k in ("namespace", "tenant")}],
            }
            for tenant, pool in self.each.items()
            for role in roles
        }
        self.create(*said)
        path = self.where.file("accounts", {"accounts": said})
        return self.pool.migrate("--accounts", path)

    def scope(self, tenant):
        return self.pool.sql(
            f"SELECT scope FROM runtime_account WHERE account='{tenant}_runtime'"
        )

    def ask(self, account, text):
        """What somebody finds out who has nothing but the password of this account."""
        done = subprocess.run(
            ["docker", "exec", "-i", self.pool.database, "psql", "-XAtq"]
            + ["-U", account, "-d", "postgres"],
            input=text,
            text=True,
            capture_output=True,
            check=False,
        )
        return done.stdout.strip(), done.stderr


@contextlib.contextmanager
def tenants(args, declared=True, **settings):
    settings = dict(transaction_targets={"transfer": TRANSFER}, **settings)
    with (
        scene(args, change=goods, tenant="alpha", **settings) as pool,
        contextlib.ExitStack() as stack,
    ):
        beta = member(stack, pool, args, "beta")
        beta.cfg.update(settings, tenant="beta", project_id=pool.cfg["project_id"])
        beta.scope["project_id"] = pool.scope["project_id"]
        both = Tenants(pool, beta)
        both.found()
        if declared:
            both.declare("control", "runtime", "adapter")
        yield both


def standing(pool):
    return pool.rpc("health", "admin")["separation"]


def ends(both, role, code, account):
    """The process says why it may not go on, and ends."""
    count = len(both.pool.processes)
    process = both.start(role, account)
    assert len(both.pool.processes) == count + 1
    assert process.wait(timeout=30) != 0
    label = f"{role}-{process.args[-1]}.log"
    text = (both.pool.out / label).read_text()
    assert code in text, text
    assert not any(secret in text for secret in both.secrets.values())


class Order:
    """An order that waits for its approval, and the account of the provider it pays."""

    def __init__(self, pool, number, key, receipt=None):
        self.pool = pool
        self.ledger = pool.root / f"target-{uid()}.sqlite"
        self.actor = Scene(pool.url, pool.cfg)
        self.actor.prefix = number
        self.file = pool.rpc(
            "upload", name="order.png", content_base64=base64.b64encode(picture()).decode()
        )["file_id"]
        self.payload = {
            "input": {"order": number, "deadline": self.actor.now + 600000},
            "request_key": key,
            "files": [self.file],
        }
        if receipt:
            self.payload["input"]["title"] = receipt
        self.receipt = pool.rpc("submit", **self.payload)
        self.id = self.actor.id = self.receipt["request_id"]
        waiting = pool.wait(self.id, "blocked")["pending_transactions"][0]
        self.key, self.digest = waiting["key"], waiting["digest"]

    def pay(self):
        actor, key = self.actor, self.key
        actor.url = self.pool.url
        for step in ("reserve", "approve"):
            more = {"amount": 10000} if step == "approve" else {}
            target(self.ledger, uid(), {"action": step, "order": actor.prefix, **more})
        actor.approved[key] = self.digest
        until_then = self.payload["input"]["deadline"]
        actor.command(
            "approver", "approve", key=key, digest=self.digest, until=until_then
        )
        actor.claim()
        out = actor.send("worker", key)
        target(self.ledger, out["key"], out["payload"], "committed")
        actor.post("worker", {"op": "yield"})
        actor.observe(self.ledger, key)
        item = self.pool.wait(self.id, "completed")
        result = item["result"]
        if "title" in self.payload["input"]:
            self.output = next(
                f["file_id"] for f in item["files"] if f["kind"] == "final"
            )
        assert result == {"confirmed": True, "order": actor.prefix}, result
        assert balances(self.ledger)["transfers"] == [(10000,)]


def single(args):
    """One account for everything works as before and says that nobody is separated. An operator
    then gives each role its own while requests wait, and nothing is lost."""
    with tenants(args, declared=False) as both:
        # The rights belong to a group, and the processes log in as a member of it.
        both.pool.sql("CREATE ROLE everything NOLOGIN")
        both.create("service")
        both.pool.sql("GRANT everything TO service")
        report = both.pool.migrate("--application", "everything")
        assert (report["applications"], report["accounts"]) == (["everything"], {})
        control = both.start("control", account="service")
        runtime = both.start("runtime", account="service")
        orders = [Order(pool, "PO-7", uid()) for pool in both.each.values()]
        for pool in both.each.values():
            work(pool, seconds=PATIENCE)
            shown = standing(pool)
            assert shown == {
                "account": "service",
                "separated": False,
                "reason": "account_has_every_scope",
            }, shown
        said = events(both.pool, "tenants.not_separated", level="warn")
        # Once in each process, however many services share the account.
        assert sorted(row["code"] for row in said) == [
            "account_has_every_scope",
            "account_has_every_scope",
            "account_is_owner",
        ], said
        # Declared while the old account still works. Then one process after the other.
        for order in orders:
            assert order.pool.rpc("get", request_id=order.id)["status"] == "blocked"
        before = both.pool.sql(KEPT)
        report = both.declare("control", "runtime")
        assert both.pool.sql(KEPT) == before
        assert set(report["accounts"]) == {
            f"{tenant}_{role}"
            for tenant in both.each
            for role in ("control", "runtime")
        }, report
        assert report["accounts"]["beta_runtime"] == {
            "role": "runtime",
            "tenants": ["beta"],
            "scopes": 1,
            "started": 1,
        }, report
        work(both.pool, seconds=PATIENCE)
        for process, role in ((control, "control"), (runtime, "runtime")):
            stop(process)
            both.start(role)
        shown = standing(both.pool)
        assert shown["reason"] == "another_account_has_every_scope", shown
        report = both.pool.migrate("--withdraw", "everything")
        assert report["applications"] == [], report
        for pool, order in zip(both.each.values(), orders, strict=True):
            assert standing(pool) == {
                "account": "control",
                "separated": True,
                "reason": None,
            }
            assert pool.rpc("submit", **order.payload) == order.receipt
            order.pay()
        ends(both, "runtime", "account_not_declared", "service")


def same_names(both):
    """The same key, file name and order number in both, and each gets its own."""
    key = uid()
    orders = {
        t: Order(pool, "PO-4711", key, receipt=uid()) for t, pool in both.each.items()
    }
    alpha, beta = orders.values()
    assert alpha.key == beta.key and alpha.id != beta.id
    # Even an equal number of a file means two files.
    held = f"SELECT count(*) FROM runtime_record WHERE kind='upload' AND body->>'file_id'='{alpha.file}'"
    assert both.pool.sql(held) == ("2" if alpha.file == beta.file else "1")
    for order in orders.values():
        order.pay()
    for order, other in ((alpha, beta), (beta, alpha)):
        receipt = order.pool.rpc("download", request_id=order.id, file_id=order.output)
        assert (
            base64.b64decode(receipt["content_base64"]).decode()
            == order.payload["input"]["title"]
        )
        for method, role in (
            ("get", "requester"),
            ("events", "requester"),
            ("archive", "admin"),
            ("diagnostics", "admin"),
            ("download", "requester"),
        ):
            params = {"file_id": other.output} if method == "download" else {}
            answer = call(order.pool, method, role, request_id=other.id, **params)
            assert "error" in answer[2] and answer[0] in (403, 404), answer
    return orders


RELATIONS = """SELECT c.relname FROM pg_class c WHERE relnamespace='public'::regnamespace
    AND relkind IN ('r','p','v','S') ORDER BY 1"""
# Those with a scope, and whether a policy guards them.
GUARDED = """SELECT c.relname,relrowsecurity FROM pg_class c JOIN pg_attribute a ON a.attrelid=c.oid
    AND attname='scope' WHERE relnamespace='public'::regnamespace AND relkind IN ('r','p')"""
# The terms of the writer belong to the log all scopes share, so those two ask for no scope.
DEFINERS = """SELECT p.proname||'('||(SELECT string_agg(CASE WHEN n=1 THEN '''{foreign}''' ELSE
      'NULL::'||format_type(t,NULL) END,',' ORDER BY n) FROM unnest(p.proargtypes) WITH ORDINALITY a(t,n))||')'
    FROM pg_proc p WHERE pronamespace='public'::regnamespace AND prosecdef AND pronargs>0
    AND proname NOT IN ('runtime_mine','runtime_open_term','runtime_refuse_term') ORDER BY 1"""


def closed(both, account, marks, foreign):
    """Every table, view and function of the runtime, as somebody with this password sees it."""
    names = both.pool.sql(RELATIONS).split()
    assert len(names) > 25, names
    seen = []
    for name in names:
        out, err = both.ask(account, f"SELECT * FROM {name}")
        if err:
            assert "permission denied" in err, (name, err)
        elif out:
            seen.append(name)
            assert not any(mark in out for mark in marks), (account, name)
    assert {"runtime_record", "runtime_events", "runtime_history"} <= set(seen), seen
    calls = both.pool.sql(DEFINERS.format(foreign=foreign)).splitlines()
    assert len(calls) > 20, calls
    for text in calls:
        out, err = both.ask(account, f"SELECT {text}")
        assert not out and ("permission denied" in err or "no such right" in err), (
            account,
            call,
            out,
            err,
        )
    return seen


def untouched(both, account, own, foreign):
    """Nothing of somebody else can be changed, added or locked, whatever names it has."""
    before = both.pool.sql(KEPT)
    record = "INSERT INTO runtime_record(scope,kind,key,body)"
    for text in (
        f"UPDATE runtime_record SET body='{{}}' WHERE scope='{foreign}' RETURNING 1",
        f"UPDATE runtime_authority SET cursor=0 WHERE scope='{foreign}' RETURNING 1",
        f"SELECT 1 FROM runtime_authority WHERE scope='{foreign}' FOR UPDATE",
        # His own table instead of the real one, for the functions of the owner to find.
        f"""CREATE TEMP TABLE runtime_account(account text,scope text,role text,tenant text);
        INSERT INTO runtime_account VALUES('{account}','{foreign}','control','beta');
        SELECT 1 FROM public.runtime_record WHERE scope='{foreign}' LIMIT 1;
        SELECT runtime_rules('{foreign}',1)""",
    ):
        out, _ = both.ask(account, text)
        assert out == "", (text, out)
    for text in (
        f"{record} VALUES('{foreign}','request','made-up','{{}}')",
        "DELETE FROM runtime_record",
        "TRUNCATE runtime_events",
        f"INSERT INTO runtime_account VALUES('{account}','{foreign}','runtime','beta')",
        "ALTER TABLE runtime_record DISABLE ROW LEVEL SECURITY",
        "SET ROLE beta_control",
        "SET SESSION AUTHORIZATION beta_control",
    ):
        _, err = both.ask(account, text)
        assert "ERROR" in err, (account, text)
    # Nor may a Runtime do in its own scope what only Control decides.
    if not account.endswith("_control"):
        for kind in ("access", "release", "audit", "quota_membership"):
            row = f"{record} VALUES('{own}','{kind}','made-up','{{}}')"
            _, err = both.ask(account, row)
            assert "row-level security" in err, (kind, err)
    assert both.pool.sql(KEPT) == before


def silent(both):
    """Who listens hears of his own scope that something happens there, and of no other."""
    own, _ = both.ask("alpha_runtime", "SELECT bell FROM runtime_authority")
    assert re.fullmatch(r"devdesk_[0-9a-f]{32}", own), own
    heard = []
    text = f'LISTEN devdesk_runtime; LISTEN "{own}"; SELECT pg_sleep(6); SELECT 1;'
    ear = threading.Thread(
        target=lambda: heard.append(both.ask("alpha_runtime", text)[0])
    )
    ear.start()
    time.sleep(1)
    for pool in both.each.values():
        work(pool, seconds=PATIENCE)
    ear.join()
    # The names of the channels are all that somebody learns who listens.
    channels = set(re.findall(r'notification "([^"]+)"', heard[0]))
    assert channels == {own}, heard


PLANS = {
    "take": "SELECT body FROM runtime_record WHERE scope='{s}' AND kind='request' AND key='r5'",
    "due": """SELECT key FROM runtime_record WHERE scope='{s}' AND kind='request' AND due<=9
        AND body->>'status'='queued' ORDER BY due,key""",
    "feed": "SELECT cursor FROM runtime_events WHERE scope='{s}' AND cursor>1 ORDER BY cursor LIMIT 9",
    "history": """SELECT event FROM runtime_history WHERE scope='{s}' AND request_id='r7'
        AND revision>0 ORDER BY revision LIMIT 9""",
}


def planned(both, own):
    """The questions a Runtime asks all the time find their index under the policy as well."""
    both.pool.sql(
        """INSERT INTO runtime_record(scope,kind,key,body,due) SELECT scope,'request','r'||n,
         jsonb_build_object('id','r'||n,'status',CASE WHEN n%500=0 THEN 'queued' ELSE 'completed' END),
         CASE WHEN n%500=0 THEN n END FROM runtime_authority, generate_series(1,5000) n;
        INSERT INTO runtime_events(scope,cursor,request_id,revision,event,checkpoint)
         SELECT scope,1000000+n,'r'||n,1,'{}','{}' FROM runtime_authority, generate_series(1,5000) n;
        ANALYZE runtime_record; ANALYZE runtime_events"""
    )
    for name, query in PLANS.items():
        text = "EXPLAIN (ANALYZE,COSTS off,TIMING off) " + query.format(s=own)
        plan, err = both.ask("alpha_runtime", text)
        assert "Index" in plan and "Seq Scan" not in plan, (name, plan, err)


def apart(args):
    """The acceptance: with the account of a Runtime nobody reads anything of another tenant."""
    with tenants(args) as both:
        for pool in both.each.values():
            pool.cfg["retention"] = retention.policy()
        control = both.start("control")
        runtime = both.start("runtime")
        orders = same_names(both)
        # Two accounts in one process never use the same session.
        users = both.pool.sql(
            """SELECT string_agg(DISTINCT usename,',' ORDER BY usename) FROM pg_stat_activity
            WHERE usename LIKE '%\\_%'"""
        )
        assert users == "alpha_control,alpha_runtime,beta_control,beta_runtime", users
        # What Control removes, it removes under its own account.
        retention.gone(both.pool, *(order.id for order in orders.values()))
        silent(both)
        guarded = dict(r.split("|") for r in both.pool.sql(GUARDED).splitlines())
        assert len(guarded) > 25 and set(guarded.values()) == {"t"}, guarded
        own, foreign = both.scope("alpha"), both.scope("beta")
        waiting = [Order(pool, "PO-4712", uid()) for pool in both.each.values()]
        beta = both.each["beta"].cfg
        marks = [foreign, waiting[1].id, beta["namespace"], beta["generation"]]
        for role in ("runtime", "adapter", "control"):
            seen = closed(both, f"alpha_{role}", marks, foreign)
            print(f"{role}: {len(seen)} tables and views with rows, none of beta")
            untouched(both, f"alpha_{role}", own, foreign)
        people, _ = both.ask(
            "alpha_runtime", f"SELECT runtime_rules('{own}',1)->'access'"
        )
        assert people in ("{}", ""), people
        for process in (runtime, control):
            stop(process)
        ends(both, "control", "account_role_mismatch", "{tenant}_runtime")
        ends(both, "runtime", "account_not_declared", "beta_runtime")
        planned(both, own)


def roles(args):
    """An order that reserves, charges, records and confirms, on the second layout of the ledger.
    Each role works with an account of its own that has no other right."""
    # Measure database role isolation, not the short reservation expiry exercised by
    # the saga suites. Under parallel builds, four round trips can exceed 10.5 s.
    with saga.deployment(args, saga.patient, saga.unhurried()) as pool:
        pool.reset()
        for process in pool.peers + pool.adapters:
            stop(process)
        pool.sql = lambda text: saga.pool_sql(pool, text).strip()
        for name in ("backfill", "activate"):
            retention.script(pool, name)
        assert pool.sql("SELECT phase FROM runtime_layout") == "active"
        names = ("control", "runtime", "adapter")
        space = {k: pool.cfg[k] for k in ("namespace", "tenant")}
        said = {name: {"role": name, "scopes": [space]} for name in names}
        path = pool.root / "accounts.json"
        path.write_text(json.dumps({"accounts": {f"o_{n}": said[n] for n in names}}))
        secret = secrets.token_hex(16)
        for name in names:
            pool.sql(f"CREATE ROLE o_{name} LOGIN PASSWORD '{secret}'")
        pool.migrate("--accounts", path)
        server = pool.cfg["database"].split("@")[1]
        account = "postgresql://o_{}:" + secret + "@" + server
        pool.cfg["database"] = account.format("control")
        pool.start("control")
        pool.cfg["database"] = account.format("runtime")
        pool.start("runtime")
        pool.cfg["database"] = account.format("adapter")
        pool.adapters = [saga.adapter(pool)]
        order = saga.Order(pool)
        for action in ("reserve", "charge", "record", "confirm"):
            order.approve(action)
        assert order.wait("nothing")["op"] == "completed"
        assert standing(pool)["separated"] is True


def knock(pool, path, token, length):
    """The answer to somebody who announces a body and never sends it."""
    host, number = pool.url.split("/")[2].split(":")
    prefix = pool.url.split(number, 1)[1]
    head = (
        f"POST {prefix}{path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\n"
        f"Content-Type: application/json\r\nContent-Length: {length}\r\n\r\n"
    )
    with socket.create_connection((host, int(number)), timeout=10) as line:
        line.sendall(head.encode())
        return int(line.recv(4096).split()[1])


def follow(pool, done):
    """A caller who follows the feed and comes back at once when a page ends his call."""
    cursor = 0
    token = pool.tokens["admin"]
    while not done.is_set():
        query = urlencode(dict(pool.scope, cursor=cursor, wait=20))
        asked = Request(
            f"{pool.url}/service/feed?{query}",
            headers={"Authorization": f"Bearer {token}"},
        )
        with contextlib.suppress(OSError), urlopen(asked, timeout=60) as answer:
            cursor = json.load(answer)["next_cursor"]
            continue
        time.sleep(0.2)


def full(args):
    """AC-15: one tenant takes every place for subscribers, and the other still subscribes.
    Whoever is unknown is refused before his body is read."""
    with tenants(args) as both:
        number, secret = port(), uid()
        both.pool.cfg["metrics"] = {"port": number, "token": secret}
        both.start("control")
        del both.pool.cfg["metrics"]
        both.start("runtime")
        alpha, beta = both.each.values()
        for pool in both.each.values():
            work(pool, seconds=PATIENCE)
        done = threading.Event()
        for _ in range(80):
            threading.Thread(target=follow, args=(alpha, done), daemon=True).start()
        feed = lambda pool: get(
            f"{pool.url}/service/feed?{urlencode(dict(pool.scope, cursor=0))}",
            pool.tokens["admin"],
        )
        for _ in range(3):
            _, _, body = until(lambda: (r := feed(alpha))[0] == 429 and r, 60)
            assert body["error"]["data"]["code"] == "rate_limited", body
            assert feed(beta)[0] == 200
        for path in ("/rpc", "/service/chunk"):
            begun = time.monotonic()
            assert knock(beta, path, "stranger-" + "x" * 32, 20_000_000) == 403
            assert time.monotonic() - begun < 5
        rows = until(
            lambda: (
                (
                    r := {
                        row["action"]: row
                        for row in beta.rpc("audit", "admin", kind="refused")["items"]
                    }
                )
                and {"rpc", "upload.chunk"} <= set(r)
                and r
            ),
            60,
        )
        assert rows["rpc"]["actor"].startswith("token:"), rows
        assert not alpha.rpc("audit", "admin", kind="refused")["items"]
        counted = scrape(number, secret)
        refused = [k for k in counted if k.startswith("devdesk_refused_calls_total")]
        assert refused and all("reason=" in name for name in refused), sorted(counted)
        done.set()


if __name__ == "__main__":
    main(__doc__, {"single": single, "apart": apart, "roles": roles, "full": full})
