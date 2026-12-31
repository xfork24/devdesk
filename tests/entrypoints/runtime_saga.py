"""Signed service -> private adapter role -> three independent SQLite targets."""

import argparse
import contextlib
import copy
import hashlib
import json
import os
import runpy
import secrets
import sqlite3
import subprocess
import tempfile
import time
from pathlib import Path

from domain_runtime import ROOT, infrastructure, port, until
from runtime_pool import Pool, at_work, stop
from runtime_release import _sign
from runtime_transactions_http import Scene, uid

TARGET = ROOT / "tests/fixtures/domain-services/saga/target.mjs"
OPS = {
    "reserve": ("stock", "release", []),
    "charge": ("bank", "refund", ["reserve"]),
    "record": ("sales", "void", ["charge"]),
    "confirm": ("stock", "return", ["reserve", "charge", "record"]),
    "adjust": ("stock", "restore", []),
}


def declaration(action):
    target, inverse, deps = OPS[action]

    def schema(name):
        return {
            "type": "object",
            "required": ["order", "action", "amount"],
            "properties": {
                "action": {"const": name},
                "order": {"type": "string"},
                "amount": {"type": "integer", "minimum": 1},
            },
        }

    saga = {
        "version": 2,
        "action": action,
        "undo": inverse,
        "owner": "order-team",
        "depends_on": deps,
        "failure": "reverse",
    }
    if action == "reserve":
        saga["reservation_ms"] = 10500
    if action in ["charge", "confirm"]:
        saga["hold"] = "reserve"
        saga["total_pointer"] = "/amount"
    if action == "charge":
        saga["undo_parts"] = [4000, 6000]
    if action == "confirm":
        saga["consumes"] = "charge"
    return {
        "target": target,
        "currency": "CNY",
        "mode": "atomic" if action == "adjust" else "compensatable",
        "key_namespace": "sales." + action,
        "batch": "atomic" if action == "adjust" else "single",
        "max_attempts": 3,
        "saga": saga,
        "result_required": True,
        "business_key": {"input_pointer": "/order", "payload_pointer": "/order"},
        "payload_schema": schema(action),
        "compensation": {
            "units_field": "amount",
            "copy_fields": ["order", "changes"] if action == "adjust" else ["order"],
            "payload_schema": schema(inverse),
        },
    }


def declarations():
    return {k: declaration(k) for k in OPS}


def package(directory, manifest):
    service = manifest["services"][0]
    service["transactions"] = declarations()
    service["input_schema"] = {
        "type": "object",
        "required": ["order", "deadline", "amount", "atomic"],
        "properties": {
            "order": {"type": "string"},
            "deadline": {"type": "integer"},
            "amount": {"type": "integer"},
            "atomic": {"type": "boolean"},
        },
    }
    with (directory / "runtime/worker.mjs").open("a") as f:
        f.write("""
handlers["intake-register.register"] = ({input,state,receipt}) => {
  const n=state?.step||0;
  const sequence=input.atomic?["adjust"]:["reserve","charge","record","confirm"];
  if (n>0 && !receipt.items[0].result_digest) throw Error("missing body");
  if(n===sequence.length)return {state:{done:true},effect:{kind:"complete",files:[],result:{order:input.order}}};
  const action=sequence[n],units=["charge","confirm"].includes(action)?input.amount:1;
  const payload={action,order:input.order,amount:units};
  if(action==="adjust")payload.changes=[{item:"A",delta:-1},{item:"B",delta:-11}];
  return {state:{step:n+1},effect:{kind:"transaction",operation:action,key:input.order,units,
      payload,expires_at:input.deadline}};
};
""")


class Target:
    """An independent party with its own process and ledger."""

    def __init__(self, pool, directory, name, number, endpoint):
        self.command = ["node", TARGET, directory, name, str(number), endpoint]
        self.pool, self.directory = pool, directory
        self.start()

    def start(self):
        self.process = subprocess.Popen(self.command, cwd=self.directory)
        self.pool.callback(stop, self.process)

    def crash(self):
        self.process.kill()
        self.process.wait(timeout=10)


def certificates(directory, names="IP:127.0.0.1"):
    """A private authority and a server certificate for this machine, made for this run only."""
    directory.mkdir()

    def openssl(*args):
        command = ["openssl", *map(str, args)]
        subprocess.run(command, cwd=directory, check=True, capture_output=True)

    curve = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes"]
    config = directory / "openssl.cnf"
    config.write_text(
        "[req]\ndistinguished_name=name\n[name]\n"
        "[ca]\nbasicConstraints=critical,CA:TRUE\nkeyUsage=keyCertSign\n"
        "[server]\nbasicConstraints=CA:FALSE\nsubjectAltName=" + names + "\n"
    )
    request = ["req", "-config", config, *curve]
    issue = ["-subj", "/CN=test authority", "-x509", "-extensions", "ca", "-days", "2"]
    openssl(*request, *issue, "-keyout", "ca.key", "-out", "ca.pem")
    openssl(*request, "-subj", "/CN=target", "-keyout", "key.pem", "-out", "server.csr")
    issue = ["-CA", "ca.pem", "-CAkey", "ca.key", "-CAcreateserial", "-days", "2"]
    extensions = ["-extfile", config, "-extensions", "server"]
    sign = ["x509", "-req", "-in", "server.csr", *issue, *extensions]
    openssl(*sign, "-out", "cert.pem")
    return {"key": str(directory / "key.pem"), "cert": str(directory / "cert.pem")}


def fixture(pool, change=package, declared=None, tls=False, capabilities=None):
    """`tls`: as in production, over HTTPS and with the default pauses between questions."""
    declared = declared or declarations()
    options = {"capabilities": capabilities} if capabilities else {}
    if tls:
        options = {
            "tls": certificates(pool.root / "authority"),
            "capabilities": {"probe": None},
        }
        pool.cfg["adapter_ca"] = str(pool.root / "authority" / "ca.pem")
    pool.target_options = options
    path = pool.root / "saga.zip"
    runpy.run_path(str(ROOT / "tests/fixtures/intake/build.py"))["build"](
        path, customize=change
    )
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    pool.cfg.update(digest=digest, packages={digest: str(path)})
    _sign(pool)
    routes = {}
    tokens = {}
    pool.targets = {}
    for name in sorted({v[0] for v in OPS.values()}):
        directory = pool.root / name
        directory.mkdir()
        tokens[name] = secrets.token_hex(32)
        (directory / "secret.json").write_text(json.dumps(tokens[name]))
        (directory / "options.json").write_text(json.dumps(options))
        p = port()
        endpoint = f"http://127.0.0.1:{p}/v2"
        pool.targets[name] = Target(pool, directory, name, p, endpoint)
        path = directory / "binding.json"
        until(path.exists)
        routes[name] = json.loads(path.read_text())
    pool.cfg.update(
        saga_fixture=not tls,
        saga_targets=routes,
        transaction_targets={
            k: {
                "target": rule["target"],
                "key_namespace": rule["key_namespace"],
                "currency": "CNY",
                "idempotent": True,
                "lookup": True,
                "close_attempt": True,
                "atomic": True,
                "compensate": True,
                "result_lookup": True,
                "max_units": 10000,
                "idempotency_window_ms": 7200000,
            }
            for k, rule in declared.items()
        },
    )
    pool.secrets = tokens


def adapter(pool):
    copy_pool = copy.copy(pool)
    copy_pool.cfg = dict(
        pool.cfg,
        adapter_keys=pool.secrets,
        adapter_identity={"principal": "dispatcher", "role": "adapter"},
    )
    proc = copy_pool.start("adapter")
    proc.home = pool.root / ("adapter-" + proc.args[-1])
    return proc


def fault(pool, action, **what):
    path = (
        pool.root
        / (
            "bank"
            if action in ("charge", "refund")
            else "stock"
            if action in ("confirm", "adjust", "reserve", "release")
            else "sales"
        )
        / (action + ".fault")
    )
    path.write_text(json.dumps(what))
    return path


def db(pool, name, sql, *args):
    with sqlite3.connect(pool.root / name / "target.db") as store:
        return store.execute(sql, args).fetchall()


class Order:
    # Seconds until the next question to a person.
    patience = 20

    def __init__(self, pool, atomic=False, order=None, **extra):
        self.pool = pool
        self.actor = Scene(pool.url, pool.cfg)
        self.order = order or uid()
        self.data = {
            "order": self.order,
            "deadline": int(time.time() * 1000) + 240000,
            "amount": 10000,
            "atomic": atomic,
            **extra,
        }
        self.request_key = self.order if order is None else uid()
        self.receipt = pool.rpc("submit", input=self.data, request_key=self.request_key)
        self.actor.id = self.receipt["request_id"]
        self.approvals = {}
        self.events = []

    def snapshot(self):
        return self.pool.rpc("get", request_id=self.actor.id)

    def wait(self, wanted=None, escalated=False):
        """The next question to a person. `escalated`: also an outcome nobody confirms."""

        def poll():
            r = self.snapshot()
            step = r.get("saga_next") or {}
            if r["status"] in ["completed", "cancelled", "failed"]:
                return {"op": r["status"], "error": r["error"]}
            if step.get("op") == "review" or step.get("op") == (wanted or "approve"):
                return step
            if escalated and step.get("escalated"):
                return step
            return None

        try:
            return until(poll, self.patience)
        except AssertionError:
            print("stuck", self.snapshot(), flush=True)
            raise

    def approve(self, action):
        step = self.wait()
        assert step["op"] == "approve", (action, step)
        key = step["key"]
        view = self.actor.command("approver", "audit", key=key)["audit"]
        assert view["payload"]["action"] == action, (action, view)
        self.events.append([action, view["payload"]["amount"]])
        self.approvals.setdefault(action, []).append(key)
        args = {
            "key": key,
            "digest": step["digest"],
            "until": self.data["deadline"],
            "cmd_id": uid(),
        }
        self.actor.command("approver", "approve", **args)
        assert self.actor.command("approver", "approve", **args)["replay"]
        return key

    def result(self, status):
        end = self.wait()
        assert end["op"] == status, (end, self.events)
        params = dict(self.pool.scope, input=self.data, request_key=self.request_key)
        if self.pool.cfg.get("recovery_only"):
            self.actor.post(
                "requester",
                {"method": "service.submit", "params": params},
                "recovery_only",
                rpc=True,
            )
        else:
            assert self.pool.rpc("submit", **params) == self.receipt
        postings = []
        for name in ("bank", "stock", "sales"):
            postings += db(
                self.pool,
                name,
                "select action,units from postings where subject=? order by rowid",
                self.order,
            )
        charge = sum(
            v if op == "charge" else -v if op == "refund" else 0 for op, v in postings
        )
        assert charge == (10000 if status == "completed" else 0)
        holds = db(
            self.pool,
            "stock",
            "select state,revision from holds where subject=?",
            self.order,
        )
        assert all(
            state
            in (["confirmed"] if status == "completed" else ["released", "expired"])
            for state, rev in holds
        ), holds
        wire = {}
        for name in ("bank", "stock", "sales"):
            for action, keys in self.approvals.items():
                if name != OPS.get(action, (None,))[0] and not any(
                    t == name and a == action for t, a, _ in OPS.values()
                ):
                    continue
                for key in keys:
                    wire[key] = db(
                        self.pool,
                        name,
                        "select op,attempt from arrival where key=? order by rowid",
                        key,
                    )
        return {
            "scope": self.pool.cfg["namespace"],
            "net": charge,
            "stock": holds,
            "arrivals": wire,
            "order": self.order,
            "request_id": self.actor.id,
            "events": self.events,
            "approved": self.approvals,
            "postings": postings,
            "status": status,
        }


def preflight(pool):
    routes = pool.cfg["saga_targets"]
    p = pool.root / "preflight.json"
    for missing in ["none", "strong_lookup", "idempotent", "compensate"]:
        other = (
            routes
            if missing == "none"
            else dict(
                routes,
                bank=json.loads((pool.root / "bank" / (missing + ".json")).read_text()),
            )
        )
        p.write_text(json.dumps(dict(pool.cfg, saga_targets=other)))
        proc = subprocess.run(
            [
                pool.host,
                "--role",
                "preflight",
                "--zip",
                pool.cfg["packages"][pool.cfg["digest"]],
                "--target",
                p,
            ],
            check=False,
            capture_output=True,
            text=True,
        )
        assert (proc.returncode == 0) == (missing == "none"), (missing, proc.stderr)
        if missing != "none":
            assert "uncertified_capability" in proc.stderr, (missing, proc.stderr)
    p.unlink()


def cases(pool):
    result = {}
    first = Order(pool)
    for action in ("reserve", "charge", "record", "confirm"):
        if action == "charge":
            fault(pool, "charge", lose=True, once=True)
        first.approve(action)
    result["success"] = first.result("completed")
    assert result["success"]["postings"].count(("charge", 10000)) == 1
    assert db(
        pool, "stock", "select state from holds where subject=?", first.order
    ) == [("confirmed",)]
    print("order committed", flush=True)
    pool.reset()
    rollback = Order(pool)
    for action in (
        "reserve",
        "charge",
        "record",
        "refund",
        "refund",
        "refund",
        "release",
    ):
        if action == "record":
            fault(pool, "record", reject=True, once=True)
        if action == "refund" and len(rollback.approvals.get("refund", [])) == 1:
            assert rollback.wait()["op"] == "approve"
            fault(pool, "refund", partial=2000, lose=True, once=True)
        rollback.approve(action)
    result["undo"] = rollback.result("failed")
    assert [v for action, v in result["undo"]["postings"] if action == "refund"] == [
        4000,
        2000,
        4000,
    ]
    assert db(
        pool, "stock", "select state from holds where subject=?", rollback.order
    ) == [("released",)]
    print("partial refunds reconciled", flush=True)
    pool.reset()
    atomic = Order(pool, True)
    atomic.approve("adjust")
    result["atomic"] = atomic.result("failed")
    assert db(pool, "stock", "select qty from slots order by item") == [(10,), (10,)]
    return result


def unhurried():
    """For scenarios that hold an order up on purpose: the reservation outlasts them."""
    rules = declarations()
    rules["reserve"]["saga"]["reservation_ms"] = 300000
    return rules


def patient(directory, manifest):
    package(directory, manifest)
    manifest["services"][0]["transactions"] = unhurried()


@contextlib.contextmanager
def deployment(args, change=package, declared=None, tls=False, capabilities=None):
    """The signed service, its private adapters and three targets on disposable storage.

    `pool.reset()` starts Control, Runtime and two adapters on an empty namespace.
    """
    from runtime_saga_faults import Proxy

    args.topology = "machines"
    args.out.mkdir(parents=True, exist_ok=True)
    os.environ["DEVDESK_SDK"] = str(ROOT / "sdk/domain")
    with tempfile.TemporaryDirectory() as work:
        root = Path(work)
        with infrastructure(root) as (name, cfg), Pool(root, cfg, args) as pool:
            pool.database = name
            fixture(pool, change, declared, tls, capabilities)
            control = pool_sql(
                pool,
                "select system_identifier::text,current_database() from pg_control_system()",
            )
            system, database = control.split("|")
            pool.cfg["arbitration"] = {
                "space": "orders",
                "system_id": system,
                "database": database,
                "targets": ["bank", "stock", "sales"],
            }
            pool.gate = Proxy(pool)
            pool.cfg["database"] = pool.gate.dsn
            pool.peers = []
            pool.adapters = []

            def reset():
                for p in pool.peers + pool.adapters:
                    stop(p)
                pool.cfg["namespace"] = uid()
                pool.fresh = True
                pool.peers = [pool.start("control"), pool.start("runtime")]
                pool.adapters = [adapter(pool), adapter(pool)]
                at_work(pool, pool.peers[1])

            pool.reset = reset
            yield pool


def pool_sql(pool, text):
    return subprocess.run(
        ["docker", "exec", "-i", pool.database]
        + ["psql", "-X", "-U", "postgres", "-Atq", "-v", "ON_ERROR_STOP=1"],
        input=text,
        text=True,
        check=True,
        capture_output=True,
    ).stdout.strip()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", type=Path, default=ROOT / "target/debug/devdesk-host")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--quick", action="store_true")
    parser.add_argument(
        "--recovery",
        action="store_true",
        help="only run the recovery and dispute section",
    )
    args = parser.parse_args()
    with deployment(args) as pool:
        preflight(pool)
        result = {}
        if not args.recovery:
            pool.reset()
            result = cases(pool)
        if not args.quick:
            from runtime_saga_matrix import matrix

            result.update(
                matrix(pool, pool.gate, Order, adapter, db, fault, args.recovery)
            )
        report = {
            "package": pool.cfg["digest"],
            "generation": pool.cfg["generation"],
            "cases": result,
        }
        (pool.out / "saga.json").write_text(json.dumps(report, indent=2))
        print("Saga scenarios passed", list(result))


if __name__ == "__main__":
    main()
