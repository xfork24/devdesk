"""What operators see: the log, the metrics, alerts that are sent out, messages that did not
arrive, who decided what, and who was refused.

`alerts` is the acceptance of M4.6: a Docker fault, an archive that stands still and a dead letter
each lead to one message with the node, the request and the reason.
"""

import contextlib
import hashlib
import hmac
import json
import os
import subprocess
import threading
import time
import urllib.error
import urllib.request
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from domain_runtime import port, until
from runtime_pool import stop
from runtime_scenes import DockerDoor, main, scene
from runtime_tools_kit import Round, ask, deployment, provisioned, refused

SECRET = "alert-secret-" + "s" * 32
HOOK = {
    "url": "https://receiver.example.test/hook",
    "secret": "hook-secret-" + "s" * 32,
}


def lines(pool):
    """Every line of every process of this scene. Each of them is one event. Other cases leave their
    logs in the same directory."""
    names = {f"{process.role}-{process.args[-1]}.log" for process in pool.processes}
    return [
        json.loads(line)
        for name in sorted(names)
        for line in (pool.out / name).read_text().splitlines()
    ]


def events(pool, name, **fields):
    return [
        row
        for row in lines(pool)
        if row["event"] == name and all(row.get(k) == v for k, v in fields.items())
    ]


def log(args):
    """One line of JSON for each event, with its place and its request, and without contents."""
    with scene(args) as pool:
        pool.start("control")
        runtime = pool.start("runtime")
        crashed = pool.submit("crash secret-title")
        assert pool.settled(crashed)["status"] == "failed"
        bad = pool.submit("plain 13800138000")
        pool.settled(bad)
        pool.archive(bad)
        pool.edit(
            f"""UPDATE runtime_record SET due=0,body='{{"id":"{bad}","through":9999}}'
                WHERE kind='archive' AND key='{bad}'"""
        )
        until(lambda: events(pool, "archive.failed", request_id=bad))
        stop(runtime)
        (failed,) = events(pool, "request.step_failed", request_id=crashed)
        assert failed["code"] == "domain_handler_rejected", failed
        assert (failed["level"], failed["role"]) == ("error", "runtime"), failed
        (first, *_) = events(pool, "archive.failed")
        assert (first["code"], first["role"]) == ("archive_changed", "control"), first
        assert events(pool, "process.stopping", role="runtime")
        rows = lines(pool)
        for row in rows:
            assert row["time"].endswith("Z") and row["role"] and row["node"], row
            assert row["level"] in ("info", "warn", "error"), row
        assert {row["service"] for row in rows if "service" in row} == {
            "demo/test/intake-register.register"
        }
        told = json.dumps(rows, ensure_ascii=False)
        password = pool.cfg["database"].split("password=")[-1].split()[0]
        for hidden in [*pool.tokens.values(), password, "secret", "13800138000"]:
            assert hidden not in told, hidden
        # A person at a terminal reads words.
        os.environ["DEVDESK_LOG_FORMAT"] = "text"
        try:
            other = pool.start("runtime")
            assert pool.settled(pool.submit("plain"))["status"] == "completed"
            stop(other)
        finally:
            del os.environ["DEVDESK_LOG_FORMAT"]
        text = max(pool.out.glob("runtime-*.log"), key=lambda p: p.stat().st_mtime)
        shown = text.read_text()
        assert " info  process.stopping " in shown and "{" not in shown, shown


def scrape(number, token=None, path="/metrics"):
    asked = urllib.request.Request(f"http://127.0.0.1:{number}{path}")
    if token:
        asked.add_header("Authorization", "Bearer " + token)
    with urllib.request.urlopen(asked, timeout=15) as answer:
        assert answer.headers["Content-Type"].startswith("text/plain; version=0.0.4")
        text = answer.read().decode()
    rows = {}
    for line in text.splitlines():
        if not line.startswith("#"):
            name, value = line.rsplit(" ", 1)
            rows[name] = float(value)
    return rows


def metrics(args):
    """Each process tells its own numbers, on its own address, only to whom it may."""
    with scene(args) as pool:
        ports = {role: port() for role in ("control", "runtime")}
        token = uuid.uuid4().hex
        pool.start("control", metrics={"port": ports["control"], "token": token})
        pool.start("runtime", metrics={"port": ports["runtime"]})
        rid = pool.submit("steps 2")
        assert pool.settled(rid)["status"] == "completed"
        pool.archive(rid)
        with contextlib.suppress(AssertionError):
            pool.rpc("get", "reviewer", request_id=rid)
        for wrong in (None, "x" * 32):
            try:
                scrape(ports["control"], wrong)
            except urllib.error.HTTPError as error:
                assert error.code == 401, error
            else:
                raise AssertionError("metrics without the token")
        try:
            urllib.request.urlopen(pool.url + "/metrics", timeout=5)
        except urllib.error.HTTPError as error:
            assert error.code == 404, error
        else:
            raise AssertionError("metrics on the public address")
        service = 'service="demo/test/intake-register.register"'
        control = scrape(ports["control"], token)
        for name, least in {
            f"devdesk_store_up{{{service}}}": 1,
            f'devdesk_request_limit{{limit="concurrency",{service}}}': 1,
            f'devdesk_nodes{{{service},state="usable"}}': 1,
            'devdesk_calls_total{method="service.submit",outcome="ok"}': 1,
            'devdesk_calls_total{method="service.get",outcome="refused"}': 1,
            'devdesk_refused_calls_total{reason="denied"}': 1,
            'devdesk_objects_total{operation="write",outcome="ok"}': 1,
            "process_resident_memory_bytes": 1 << 20,
        }.items():
            assert control.get(name, 0) >= least, (name, control)
        runtime = scrape(ports["runtime"])
        for name, least in {
            "devdesk_places": 1,
            "devdesk_node_usable": 1,
            f"devdesk_store_up{{{service}}}": 1,
            'devdesk_steps_total{outcome="done"}': 3,
            'devdesk_claims_total{outcome="taken"}': 1,
            'devdesk_database_connections{purpose="work",state="limit"}': 1,
        }.items():
            assert runtime.get(name, 0) >= least, (name, runtime)
        assert runtime["devdesk_requests_running"] == 0
        told = "\n".join([*control, *runtime])
        for hidden in [rid, token, *pool.tokens.values(), "requester", "reviewer"]:
            assert hidden not in told, hidden
        # Without its store a Control still answers, and says what is missing.
        subprocess.run(["docker", "pause", pool.database], check=True)
        try:
            began = time.monotonic()
            blind = scrape(ports["control"], token)
            assert time.monotonic() - began < 10
            assert blind[f"devdesk_store_up{{{service}}}"] == 0, blind
            assert not any(name.startswith("devdesk_requests{") for name in blind)
        finally:
            subprocess.run(["docker", "unpause", pool.database], check=True)
        until(lambda: scrape(ports["control"], token)[f"devdesk_store_up{{{service}}}"])


class Receiver:
    """Takes what is sent to it, unless it is told to be away, and checks who sent it."""

    def __init__(self):
        self.taken, self.refused, self.away = [], 0, False
        receiver = self

        class Take(BaseHTTPRequestHandler):
            def do_POST(self):
                body = self.rfile.read(int(self.headers["Content-Length"]))
                if receiver.away:
                    receiver.refused += 1
                    self.send_response(503)
                else:
                    stamp = self.headers["X-DevDesk-Timestamp"]
                    signed = f"{stamp}.".encode() + body
                    right = hmac.new(SECRET.encode(), signed, hashlib.sha256)
                    given = self.headers["X-DevDesk-Signature"]
                    assert given.endswith(right.hexdigest()), given
                    row = json.loads(body)
                    assert self.headers["X-DevDesk-Delivery"] == row["id"]
                    assert self.headers["X-DevDesk-Event"] == row["type"]
                    receiver.taken.append(row)
                    self.send_response(204)
                self.end_headers()

            def log_message(self, *_):
                pass

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Take)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.settings = {
            "url": f"http://127.0.0.1:{self.server.server_port}/alerts",
            "secret": SECRET,
            "private": True,
        }

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.server.shutdown()
        self.server.server_close()

    def told(self, alert, kind="alert.started"):
        return [r for r in self.taken if (r["alert"], r["type"]) == (alert, kind)]


def alerts(args):
    """A Docker fault, an archive that stands still and a dead letter. Two Controls tell each of
    them once, and once more when it is over."""
    door = DockerDoor()
    door.open()
    with (
        Receiver() as receiver,
        scene(args, lease_ms=15000, webhook=HOOK, alerts=receiver.settings) as pool,
    ):
        first = pool.start("control")
        with door.used():
            pool.start("runtime")
        done = pool.submit("plain first")
        assert pool.settled(done)["status"] == "completed"
        pool.archive(done)
        # The deployment gets another callback address. Old events are not sent there.
        stop(first)
        pool.cfg["webhook"] = {**HOOK, "url": "https://other.example.test/hook"}
        pool.start("control"), pool.start("control")
        pool.edit(
            f"""UPDATE runtime_record SET due=0 WHERE kind='webhook';
                UPDATE runtime_record SET due=0,body='{{"id":"{done}","through":9999}}'
                WHERE kind='archive' AND key='{done}'"""
        )
        held = pool.submit("slow 8000")
        until(lambda: pool.row(held)["status"] == "running", 40)
        door.close()
        expected = {
            "node_unusable": ("runtime-", held, "docker_daemon_unavailable"),
            "archive_failing": ("control-", done, "archive_changed"),
            "webhook_dead": ("control-", done, "target_changed"),
        }
        until(lambda: all(receiver.told(alert) for alert in expected), 90)
        for alert, (node, rid, reason) in expected.items():
            (told,) = receiver.told(alert)
            assert told["node"].startswith(node), told
            assert told["reason"] == reason and told["count"] >= 1, told
            assert rid in [r["request_id"] for r in told["requests"]], told
            assert told["service"] == pool.scope["service"], told
        health = pool.rpc("health", "admin")
        assert set(expected) <= {d["alert"] for d in health["alert_details"]}, health
        # The receiver has a message a moment before the store knows that it has arrived.
        quiet = {"pending": 0, "failing": 0}
        until(lambda: pool.rpc("health", "admin")["alert_delivery"] == quiet, 20)
        # The receiver is away while everything is repaired. Nothing is lost.
        receiver.away = True
        door.open()
        assert pool.settled(held, 90)["status"] == "completed"
        last = pool.sql(
            f"SELECT body->'revision' FROM runtime_record WHERE key='{done}' AND kind='request'"
        )
        pool.edit(
            f"""UPDATE runtime_record SET due=0,body='{{"id":"{done}","through":{last}}}'
                WHERE kind='archive' AND key='{done}'"""
        )
        dead = pool.rpc("deliveries", "admin", state="dead")["items"]
        pool.rpc(
            "deliveries.update",
            "admin",
            action="discard",
            reason="the receiver is gone",
            command_id=uuid.uuid4().hex,
            deliveries=[d["delivery_id"] for d in dead],
        )
        health = until(
            lambda: (
                (h := pool.rpc("health", "admin"))
                and "alert_undelivered" in h["alerts"]
                and h
            ),
            90,
        )
        assert health["alert_delivery"]["failing"] >= 1, health["alert_delivery"]
        assert "503" in health["alert_delivery"]["last_error"], health["alert_delivery"]
        receiver.away = False
        over = lambda alert: receiver.told(alert, "alert.ended")
        until(lambda: all(over(alert) for alert in expected), 90)
        until(lambda: "alert_undelivered" not in pool.rpc("health", "admin")["alerts"])
        for alert in expected:
            (began,), (ended,) = receiver.told(alert), over(alert)
            assert ended["started_at"] == began["started_at"] < ended["ended_at"]
            assert ended["id"] != began["id"]
        assert events(pool, "alert.started", alert="webhook_dead", request_id=done)
        assert "alert-secret" not in json.dumps(lines(pool))
        (args.out / "alerts.json").write_text(json.dumps(receiver.taken, indent=2))


def deliveries(args):
    """An administrator finds what did not arrive and why, and sends it again as the same event."""
    with scene(args, webhook=HOOK) as pool:
        first = pool.start("control")
        pool.start("runtime")
        rids = [pool.submit(f"plain {n}") for n in range(3)]
        for rid in rids:
            assert pool.settled(rid)["status"] == "completed"
        until(
            lambda: (
                pool.sql(
                    "SELECT count(*) FROM runtime_record WHERE kind='webhook' AND body?'last_error'"
                )
                == "3"
            )
        )
        waiting = pool.rpc("deliveries", "admin", state="pending")
        assert len(waiting["items"]) == 3 and waiting["waiting"]["retrying"] == 3, (
            waiting
        )
        assert all(d["state"] == "retry" and d["last_error"] for d in waiting["items"])
        stop(first)
        pool.cfg["webhook"] = {**HOOK, "url": "https://other.example.test/hook"}
        pool.start("control")
        pool.edit("UPDATE runtime_record SET due=0 WHERE kind='webhook'")
        dead = lambda: pool.rpc("deliveries", "admin", state="dead")["items"]
        until(lambda: len(dead()) == 3)
        assert "webhook_dead" in pool.rpc("health", "admin")["alerts"]
        for row in dead():
            assert row["reason"] == "target_changed" and row["node"] and row["dead_at"]
            assert row["request_id"] in rids and row["type"] == "request.completed"
        page = pool.rpc("deliveries", "admin", state="dead", limit=2)
        rest = pool.rpc(
            "deliveries", "admin", state="dead", limit=2, cursor=page["next_cursor"]
        )
        assert len(page["items"] + rest["items"]) == 3 and rest["next_cursor"] is None
        (one,) = pool.rpc("deliveries", "admin", request_id=rids[0])["items"]
        token = pool.tokens["admin"]
        order = dict(
            action="resend",
            reason="new address",
            command_id=uuid.uuid4().hex,
            deliveries=[one["delivery_id"]],
        )
        done = ask(pool, token, "deliveries.update", **order)
        assert ask(pool, token, "deliveries.update", **order) == done
        refused(
            "denied",
            lambda: ask(pool, pool.tokens["requester"], "deliveries.update", **order),
        )
        again = {**order, "command_id": uuid.uuid4().hex}
        refused("not_dead", lambda: ask(pool, token, "deliveries.update", **again))
        sent = until(
            lambda: (
                (r := pool.rpc("deliveries", "admin", request_id=rids[0])["items"][0])
                and r["attempts"] == 1
                and r
            )
        )
        assert sent["delivery_id"] == one["delivery_id"] and sent["resent"] == 1, sent
        assert len(dead()) == 2
        rows = pool.rpc("audit", "admin", kind="delivery")["items"]
        assert [r["request_id"] for r in rows] == [rids[0]], rows
        assert rows[0]["action"] == "resend" and rows[0]["reason"] == "new address"


def audit(args):
    """Every decision in one form, found by time, kind, person and request, page by page."""
    with scene(args) as pool:
        pool.start("control")
        pool.start("runtime")
        for n, paused in enumerate((True, False)):
            pool.rpc(
                "admission",
                "admin",
                paused=paused,
                expected_revision=n,
                reason=f"change {n}",
                command_id=uuid.uuid4().hex,
            )
        ask(
            pool,
            pool.tokens["admin"],
            "access.revoke",
            principal="observer",
            role="observer",
            expected_epoch=1,
            command_id=uuid.uuid4().hex,
        )
        bad = pool.submit("illegal")
        pool.settled(bad)
        find = lambda **asked: pool.rpc("audit", "admin", **asked)["items"]
        rows = find()
        assert [(r["kind"], r["action"]) for r in rows] == [
            ("access", "revoke"),
            ("admission", "resume"),
            ("admission", "pause"),
            ("policy", "apply"),
        ], rows
        assert all(r["actor"] == "admin" and r["role"] == "admin" for r in rows[:3])
        assert rows[0]["detail"]["principal"] == "observer"
        (pause,) = [r for r in find(kind="admission") if r["action"] == "pause"]
        assert pause["reason"] == "change 0"
        assert find(since=pause["at"], until=pause["at"] + 1)[-1] == pause
        assert find(actor="nobody else") == []
        seen, cursor = [], None
        while True:
            page = pool.rpc("audit", "admin", limit=1, cursor=cursor)
            seen += page["items"]
            cursor = page["next_cursor"]
            if not cursor:
                break
        assert seen == rows
        token = pool.tokens["requester"]
        refused("denied", lambda: ask(pool, token, "audit"))
        refused(
            "invalid_params",
            lambda: ask(pool, pool.tokens["admin"], "audit", princpal="x"),
        )
        used = pool.sql(
            """SET enable_seqscan=off; EXPLAIN SELECT key,body FROM runtime_record WHERE scope='x'
               AND kind='audit' AND body->>'actor'='y' ORDER BY (body->>'at')::bigint DESC,key DESC LIMIT 5"""
        )
        assert "runtime_audit_actor" in used, used


def refusals(args):
    """Who was refused what and why, in one row however often he repeats it."""
    with scene(args) as pool:
        pool.start("control")
        rid = pool.submit("plain")
        tokens, stranger = pool.tokens, "stranger-" + "x" * 32
        for _ in range(20):
            refused(
                "denied", lambda: ask(pool, tokens["reviewer"], "get", request_id=rid)
            )
            refused("denied", lambda: ask(pool, stranger, "get", request_id=rid))
        refused("denied", lambda: ask(pool, "short", "get", request_id=rid))
        refused(
            "denied", lambda: ask(pool, tokens["admin"], "<made up>", request_id=rid)
        )
        find = lambda: pool.rpc("audit", "admin", kind="refused")["items"]
        rows = until(
            lambda: (r := find()) and sum(x["count"] for x in r) == 42 and r, 60
        )
        by = {row["actor"]: row for row in rows}
        digest = hashlib.sha256(stranger.encode()).hexdigest()
        assert set(by) == {"reviewer", f"token:{digest}", "nobody", "admin"}, by
        assert by["reviewer"]["count"] == by[f"token:{digest}"]["count"] == 20
        row = by["reviewer"]
        assert (row["action"], row["reason"]) == ("service.get", "denied"), row
        assert row["role"] == "reviewer" and row["at"] <= row["last_at"]
        assert by["admin"]["action"] == "unknown"
        everything = pool.sql("SELECT string_agg(body::text,' ') FROM runtime_record")
        assert stranger not in everything and "made up" not in everything
        # A thousand invented tokens do not make a thousand rows.
        for _ in range(300):
            refused(
                "denied", lambda: ask(pool, uuid.uuid4().hex, "get", request_id=rid)
            )
        rows = until(
            lambda: (r := find()) and sum(x["count"] for x in r) == 342 and r, 60
        )
        assert len(rows) <= 4 + 32 and "others" in {row["actor"] for row in rows}, len(
            rows
        )


def agents(args):
    """A write that waits for a person is not a late agent, and its withdrawal waits for whoever
    may withdraw it."""
    with deployment(args, approval_warning_ms=1000) as pool:
        provisioned(pool)
        work = Round(pool, "waits")
        assert work.issue("stock.bolt", 1)["status"] == "awaiting_approval"
        named = lambda name: until(
            lambda: next(
                (
                    d
                    for d in pool.rpc("health", "admin")["alert_details"]
                    if d["alert"] == name
                ),
                None,
            ),
            40,
        )
        late = named("tool_approval_overdue")
        assert [r["request_id"] for r in late["requests"]] == [work.id], late
        assert late["reason"] == "write_unanswered", late
        assert "model_overdue" not in pool.rpc("health", "admin")["alerts"]
        work.approve()
        assert work.issue("stock.bolt", 1)["status"] == "committed"
        pool.rpc("cancel", request_id=work.id, command_id=uuid.uuid4().hex)
        items = pool.rpc("requests", "admin", responsible="compensator")["items"]
        assert [(i["request_id"], i["responsible"]) for i in items] == [
            (work.id, "compensator")
        ], items
        pool.edit(
            f"""UPDATE runtime_record SET body=body||'{{"progress_at":1}}'
                WHERE kind='request' AND key='{work.id}'"""
        )
        late = named("rollback_overdue")
        assert [r["request_id"] for r in late["requests"]] == [work.id], late
        about = {"request_id": work.id, "command_id": uuid.uuid4().hex}
        plan = pool.rpc("agent.review_rollback", "compensator", **about)
        pool.rpc("agent.rollback", "compensator", digest=plan["digest"], **about)
        assert pool.rpc("get", request_id=work.id)["status"] == "cancelled"
        rows = pool.rpc("audit", "admin", request_id=work.id)["items"]
        assert [(r["actor"], r["action"]) for r in rows] == [
            ("compensator", "rollback"),
            ("approver", "approve_tool"),
        ], rows
        assert pool.rpc("requests", "admin", responsible="compensator")["items"] == []


def workers(args):
    """An adapter counts its calls to a target, an executor its turns, model calls and tokens."""
    import runtime_executor as executing
    import runtime_saga as saga

    with saga.deployment(args) as pool:
        pool.reset()
        for one in pool.adapters:
            stop(one)
        number, shared = port(), pool.cfg
        pool.cfg = {**shared, "metrics": {"port": number}}
        pool.adapters = [saga.adapter(pool)]
        pool.cfg = shared
        order = saga.Order(pool)
        step = order.wait()
        view = order.actor.command("approver", "audit", key=step["key"])["audit"]
        order.approve(view["payload"]["action"])
        rows = until(
            lambda: (
                (r := scrape(number))
                and any("devdesk_target_calls_total{" in name for name in r)
                and r
            ),
            60,
        )
        calls = {n: v for n, v in rows.items() if n.startswith("devdesk_target_calls")}
        assert any('outcome="answered"' in name for name in calls), calls
        assert not any(order.receipt["request_id"] in name for name in rows)
        assert rows['devdesk_build_info{role="adapter",version="0.6.0"}'] == 1

    provider, number = executing.Provider().start(), port()
    policy = executing.policy(budget=100_000, cost=900)
    with executing.governed(args, policy) as pool:
        executing.open_pool(pool)
        turn = executing.Executor(pool, provider, metrics={"port": number}).start()
        rid = pool.submit("plain")
        assert executing.note(pool, rid) == "done"
        rows = until(
            lambda: (
                (r := scrape(number))
                and r.get('devdesk_agent_turns_total{outcome="delivered"}')
                and r
            )
        )
        assert rows['devdesk_model_calls_total{outcome="answered"}'] >= 1, rows
        assert rows['devdesk_model_tokens_total{kind="output"}'] > 0, rows
        assert not any(rid in name or "stand-in" in name for name in rows)
        told = [json.loads(line) for line in turn.said().splitlines()]
        mine = [r for r in told if r.get("request_id") == rid]
        assert {"agent.turn_claimed", "agent.delivered"} <= {r["event"] for r in mine}
        assert all(r["role"] == "agent" and r["node"] for r in told), told
        assert executing.KEY not in turn.said()


CASES = {
    "log": log,
    "metrics": metrics,
    "alerts": alerts,
    "deliveries": deliveries,
    "audit": audit,
    "refusals": refusals,
    "agents": agents,
    "workers": workers,
}

if __name__ == "__main__":
    main(__doc__, CASES)
