"""`devdesk-host --role agent` carries out the turns of agents: Pi in a container without network,
a gateway that holds the credential, and a provider that speaks the real wire but judges nothing.

Needs Docker. It builds the image of the agent, or takes the one named in DEVDESK_AGENT_IMAGE.
"""

import atexit
import functools
import http.server
import json
import os
import re
import signal
import subprocess
import sys
import time
import urllib.error
import urllib.request
import uuid
from pathlib import Path

import runtime_retention as retention
from domain_runtime import ROOT, port, until
from model_stand_in import Provider, serve
from runtime_pool import crash
from runtime_scenes import main
from runtime_tools_kit import ask, balances, deployment, open_pool, provisioned, writes
from runtime_turns import account, costs, governed
from runtime_turns import provider as policy

KEY = "stand-in-credential-0123456789"
PRICES = {"input": 1_000_000, "cached": 0, "output": 1_000_000}


@functools.cache
def image():
    named = os.environ.get("DEVDESK_AGENT_IMAGE")
    if named:
        return named
    # Reuse the immutable result across all executors in this process. Concurrent
    # suites may build the same recipe, so never delete by tag or by base layer.
    run = uuid.uuid4().hex
    build = ["docker", "build", "--quiet", "--label=devdesk.managed-by=devdesk",
             "--label=devdesk.purpose=test-agent", "--label=devdesk.run=" + run,
             ROOT / "scripts/domain/deploy/agent-image"]
    ident = subprocess.check_output(build, text=True).strip()
    if not re.fullmatch(r"sha256:[a-f0-9]{64}", ident):
        raise RuntimeError("missing immutable test image ID")
    atexit.register(remove_image, ident, run)
    return ident


def remove_image(ident, run):
    template = ('{{.Id}} {{index .Config.Labels "devdesk.managed-by"}} '
                '{{index .Config.Labels "devdesk.purpose"}} '
                '{{index .Config.Labels "devdesk.run"}} {{len .RepoTags}}')
    check = subprocess.run(["docker", "image", "inspect", "--format", template, ident],
                           text=True, capture_output=True, timeout=15)
    if check.returncode == 0 and check.stdout.strip() == f"{ident} devdesk test-agent {run} 0":
        subprocess.run(["docker", "image", "rm", "--no-prune", ident],
                       stdout=subprocess.DEVNULL, timeout=30)


def halt(proc):
    """An orderly stop. A call that is under way may take the time that the unit gives it."""
    if proc.poll() is None:
        proc.terminate()
        proc.wait(timeout=150)


def containers(pool):
    """Include all executors of this scene, including stopped or crashed predecessors."""
    named = ["docker", "ps", "--filter", "name=devdesk-agent-"]
    owners = pool.agent_pids
    assert owners
    # Docker combines filters on separate label values using AND on some engines.
    # One listing also avoids a race between checking two successive owners.
    named.extend(["--format", '{{.ID}} {{.Label "devdesk.agent.pid"}}'])
    rows = subprocess.check_output(named, text=True).splitlines()
    return [row.split()[0] for row in rows if row.partition(" ")[2] in owners]


def nothing_left(pool):
    """A turn delivers first and takes its container away afterwards."""
    until(lambda: containers(pool) == [], 20)


class Executor:
    """One executing process and its private configuration."""

    def __init__(self, pool, provider, controls=None, **settings):
        self.pool, self.provider = pool, provider
        self.label = f"agent-{port()}"
        home = pool.root / self.label
        home.mkdir()
        self.conf = home / "agent.json"
        self.conf.touch(mode=0o600)
        self.log = pool.out / f"{self.label}.log"
        self.cfg = {
            "controls": controls or [pool.url],
            "token": pool.tokens["worker"],
            "project_id": pool.scope["project_id"],
            "service": pool.scope["service"],
            "version": pool.scope["version"],
            "image": image(),
            "models": {
                "none": {
                    "endpoint": provider.url,
                    "protocol": "openai-completions",
                    "name": "stand-in-1",
                    "credential": KEY,
                    "context_window": 32000,
                    "max_output_tokens": 2000,
                    "prices": PRICES,
                }
            },
            **settings,
        }

    def command(self):
        self.conf.write_text(json.dumps(self.cfg))
        env = {
            name: value
            for name, value in os.environ.items()
            if not name.endswith(("_KEY", "_TOKEN"))
        }
        return [self.pool.host, "--role", "agent"], {
            **env,
            "DEVDESK_CLUSTER_CONFIG": str(self.conf),
        }

    def start(self):
        command, env = self.command()
        with self.log.open("ab") as log:
            self.proc = subprocess.Popen(command, env=env, stderr=log, stdout=log)
        if not hasattr(self.pool, "agent_pids"):
            self.pool.agent_pids = set()
        self.pool.agent_pids.add(str(self.proc.pid))
        self.pool.callback(halt, self.proc)
        until(self.ready, 60)
        return self

    def ready(self):
        assert self.proc.poll() is None, self.said()
        return "agent.ready" in self.said()

    def check(self):
        command, env = self.command()
        return subprocess.run(
            [*command, "--check"],
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )

    def said(self):
        return self.log.read_text()


def ended(pool, rid, status="completed"):
    row = pool.settled(rid, 150)
    assert row["status"] == status, (row, pool.row(rid)["round"])
    return row


def note(pool, rid):
    return ended(pool, rid)["result"]["note"]


def completes(args):
    """Requests go from submission to completion with nobody attending."""
    provider = Provider().start()
    with governed(args, policy(budget=100_000, cost=900)) as pool:
        open_pool(pool)
        executor = Executor(pool, provider)
        checked = executor.check()
        assert checked.returncode == 0, checked.stderr
        assert provider.calls == [], "the check of a node asks no model"
        executor.start()
        for title, expected in {
            "plain": "done",
            "look around": "seen",
            "wrong first": "corrected",
            "written down": "written",
        }.items():
            rid = pool.submit(title)
            assert note(pool, rid) == expected, title
            if title == "look around":
                def observations():
                    rows = [json.loads(line) for line in executor.said().splitlines()
                            if line.startswith("{") and line.endswith("}")]
                    return [r for r in rows if r.get("request_id") == rid and
                            r["event"] in ("agent.container_started", "agent.call_budget")]
                budget_rows = observations()
                calls_seen = [r for r in budget_rows if r["event"] == "agent.call_budget"]
                assert len(calls_seen) == 2 and all(r["settled"] for r in calls_seen), budget_rows
                for row in calls_seen:
                    assert 0 < row["allowed_ms"] <= row["available_ms"] - 8000, row
                assert any("startup_ms" in r for r in budget_rows)
                (pool.out / "turn-budget.json").write_text(json.dumps(budget_rows, indent=2))
        calls = provider.of("look around")
        assert len(calls) == 2
        [row] = costs(pool, rid)
        counted = {"sent": 1, "input": 800, "cached": 200, "output": 50, "micros": 850}
        assert counted.items() <= row["counted"].items(), row
        assert row["charge"] == 900 and not row["exceeded"]
        assert account(pool)["slots"] == {}
        for call in provider.calls:
            assert call["path"] == "/v4/chat/completions"
            assert call["authorization"] == "Bearer " + KEY
            assert call["body"]["model"] == "stand-in-1"
            assert call["body"]["max_tokens"] <= 2000
            names = [t["function"]["name"] for t in call["body"]["tools"]]
            assert sorted(names) == ["deliver", "issue", "round_input"], names
        nothing_left(pool)
        private(pool, executor, provider)


def private(pool, executor, provider):
    """Neither the provider nor a log learns what belongs to somebody else."""
    seen = json.dumps(provider.calls, ensure_ascii=False)
    assert pool.tokens["worker"] not in seen
    logs = "".join(path.read_text() for path in pool.out.glob("*.log"))
    for word in (KEY, pool.tokens["worker"], "look around", "corrected", "装配需要"):
        assert word not in logs, word


def sealed(args):
    """What the container of a turn can see, looked at from inside while the model thinks."""
    provider = Provider().start()
    provider.hold.clear()
    with deployment(args) as pool:
        open_pool(pool)
        executor = Executor(pool, provider).start()
        rid = pool.submit("plain")
        until(lambda: provider.calls, 90)
        [container] = containers(pool)
        about = json.loads(subprocess.check_output(["docker", "inspect", container]))[0]
        assert about["HostConfig"]["NetworkMode"] == "none"
        assert about["HostConfig"]["ReadonlyRootfs"] and about["Mounts"] == []
        assert about["HostConfig"]["CapDrop"] == ["ALL"]
        inside = (
            "cat /proc/*/environ /proc/*/cmdline; "
            "find /state /run/devdesk /work -type f -exec cat {} +; "
            'node -e \'fetch("https://1.1.1.1").then(()=>console.log("OUT"),'
            '()=>console.log("CLOSED"))\''
        )
        shown = subprocess.run(
            ["docker", "exec", container, "sh", "-c", inside],
            capture_output=True,
            check=False,
        ).stdout.decode(errors="replace")
        assert "CLOSED" in shown and "plain" in shown, "the look inside saw nothing"
        for secret in (KEY, pool.tokens["worker"], provider.url, pool.url):
            assert secret not in shown
        grants = re.findall(r'"grant"', shown)
        assert grants == [], "the grant stays with the executor"
        # Another model, another method and another host do not get through.
        foreign = ["docker", "exec", container, "node", "-e", FOREIGN]
        denied = subprocess.Popen(foreign, stdout=subprocess.DEVNULL)
        time.sleep(1)
        provider.hold.set()
        until(lambda: "网关" in executor.said(), 60)
        denied.wait(timeout=60)
        nothing_left(pool)
        # The answer was paid for and kept, so the next turn needs no model.
        assert note(pool, rid) == "done"
        assert len(provider.calls) == 1


FOREIGN = """
fetch("http://127.0.0.1:8080/files", { method: "POST", body: "{}" })
  .then((r) => r.text().then((t) => console.log(r.status, t)), (e) => console.log(String(e)));
"""


def asks(args):
    """A write waits for a person without an executor, and goes on after the decision."""
    provider = Provider().start()
    with deployment(args) as pool:
        provisioned(pool).deliver()
        Executor(pool, provider).start()
        rid = pool.submit("issue 3")
        token = pool.tokens["approver"]

        def asked():
            return ask(pool, token, "approvals", request_id=rid)["items"]

        [item] = until(asked, 90)
        until(lambda: containers(pool) == [] and pool.row(rid)["round"]["grant"] is None)
        spent = len(provider.of("issue 3"))
        assert spent == 1
        # The only slot of the executor is free while the person thinks.
        assert note(pool, pool.submit("plain")) == "done"
        assert len(provider.of("issue 3")) == spent, "nobody asked the model again"
        decide = {k: item[k] for k in ("call", "digest")}
        where = {"request_id": rid, "round_id": pool.row(rid)["round"]["id"]}
        ask(pool, token, "agent.approve_tool", **where, **decide)
        assert note(pool, rid) == "issued"
        assert writes(pool, rid) == 1 and balances(pool)["stock.bolt"] == 7
        rid = pool.submit("issue 2")
        [item] = until(asked, 90)
        decide = {k: item[k] for k in ("call", "digest")}
        until(lambda: pool.row(rid)["round"]["grant"] is None)
        where = {"request_id": rid, "round_id": pool.row(rid)["round"]["id"]}
        ask(pool, token, "agent.reject_tool", **where, **decide, reason="库存留给别人")
        assert note(pool, rid) == "not issued"
        assert writes(pool, rid) == 0 and balances(pool)["stock.bolt"] == 7
        # The decision comes while the executor still puts its container away.
        rid = pool.submit("issue 1")
        [item] = until(asked, 90)
        decide = {k: item[k] for k in ("call", "digest")}
        where = {"request_id": rid, "round_id": pool.row(rid)["round"]["id"]}
        ask(pool, token, "agent.approve_tool", **where, **decide)
        assert note(pool, rid) == "issued"
        assert writes(pool, rid) == 1 and balances(pool)["stock.bolt"] == 6


class Door:
    """The way of one executor to Control. It can break for good right after a certain call has
    arrived, so that the answer is lost and nothing gets through any more."""

    def __init__(self, pool, certificate=None):
        self.pool, self.breaks_after, self.broken = pool, None, False
        door = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *_):
                pass

            def do_GET(self):
                door.forward(self, None)

            def do_POST(self):
                body = self.rfile.read(int(self.headers["Content-Length"]))
                door.forward(self, body)

        self.server = serve(Handler, certificate)
        self.port = self.server.server_address[1]
        self.url = f"http://127.0.0.1:{self.port}"

    def forward(self, handler, body):
        handler.close_connection = True
        if self.broken:
            return
        method = json.loads(body)["method"] if body else ""
        request = urllib.request.Request(
            self.pool.url + handler.path,
            data=body,
            headers={
                "Content-Type": "application/json",
                "Authorization": handler.headers["Authorization"],
            },
        )
        try:
            with urllib.request.urlopen(request, timeout=60) as reply:
                status, data = reply.status, reply.read()
        except urllib.error.HTTPError as error:
            status, data = error.code, error.read()
        except OSError:
            return
        if self.breaks_after and method == "service.agent." + self.breaks_after:
            self.broken = True
        if self.broken:
            return
        handler.send_response(status)
        handler.send_header("Content-Length", str(len(data)))
        handler.end_headers()
        handler.wfile.write(data)


def unresolved(pool, rid):
    health = pool.rpc("health", "admin")
    rows = [r["request_id"] for r in health["agents"]["unresolved"]]
    return rid in rows and "agent_turn_unresolved" in health["alerts"]


def survives(args):
    """An executor is killed or cut off in the middle of a turn, and another one goes on, but only
    where nothing can be paid twice."""
    provider = Provider().start()
    with deployment(args) as pool:
        pool.cfg["agents"]["clerk"]["grant_ms"] = 25_000
        open_pool(pool)

        # Killed before the first call: nothing was paid, so another node simply does it.
        first = Executor(pool, provider).start()
        early = pool.submit("plain early")
        until(lambda: pool.row(early).get("round", {}).get("grant"), 60)
        crash(first.proc)
        assert provider.of("plain early") == []
        second = Executor(pool, provider).start()
        assert note(pool, early) == "done"
        round_ = pool.row(early)["round"]
        assert round_["resolution"]["proof"] == "no_model_call", round_
        assert len(provider.of("plain early")) == 1
        halt(second.proc)

        # Cut off after an answer that was kept: the conversation goes on where it stood, and a
        # delivery that has been paid for is delivered.
        for title, expected, calls in (
            ("twice", "in two calls", 2),
            ("plain kept", "done", 1),
        ):
            door = Door(pool)
            door.breaks_after = "settle"
            cut = Executor(pool, provider, controls=[door.url]).start()
            kept = pool.submit(title)
            until(lambda: door.broken, 60)
            assert len(provider.of(title)) == 1
            third = Executor(pool, provider).start()
            assert note(pool, kept) == expected
            proof = pool.row(kept)["round"]["resolution"]["proof"]
            assert proof == "answers_recorded"
            assert len(provider.of(title)) == calls, "no call was made twice"
            until(
                lambda: any(
                    e in cut.said() for e in ('"how":"left"', "agent.not_handed_over")
                ),
                60,
            )
            crash(cut.proc)
            halt(third.proc)

        # Killed in the middle of a call: it may have been paid for, and stays with a person.
        provider.hold.clear()
        fourth = Executor(pool, provider).start()
        unknown = pool.submit("plain late")
        until(lambda: provider.of("plain late"), 60)
        crash(fourth.proc)
        provider.hold.set()
        fifth = Executor(pool, provider).start()
        until(lambda: unresolved(pool, unknown), 60)
        assert note(pool, pool.submit("plain other")) == "done", "others go on"
        time.sleep(3)
        assert len(provider.of("plain late")) == 1, "no automatic second paid call"
        assert pool.rpc("get", request_id=unknown)["status"] == "waiting_agent"
        until(lambda: containers(pool) == [], 40)
        halt(fifth.proc)


def refuses(args):
    """Providers that are busy, down or gone, and models that make no sense."""
    provider = Provider().start()
    with deployment(args) as pool:
        open_pool(pool)
        executor = Executor(pool, provider).start()
        limited = pool.submit("limited 1")

        def told():
            row = pool.rpc("get", request_id=limited)
            return row.get("last_step_error")

        assert until(told, 90)["code"] == "model_rate_limited"
        [row] = pool.rpc("health", "admin")["agents"]["set_back"]
        assert row["code"] == "model_rate_limited" and row["times"] == 1
        assert note(pool, limited) == "done"
        assert len(provider.of("limited 1")) == 2
        for title, words in {
            "nonsense": "delivery_rejected",
            "long answer": "delivery_rejected",
        }.items():
            rid = pool.submit(title)
            row = ended(pool, rid, "failed")
            assert row["error"]["code"] == words, row
            assert len(provider.of(title)) == 1, "a paid answer is not asked for again"
        decision = pool.row(rid)["round"]["decision"]
        assert "max_tokens" in decision["note"], decision
        broken = pool.submit("broken")
        until(
            lambda: (
                (told_ := pool.rpc("get", request_id=broken))
                and (told_.get("last_step_error") or {}).get("code")
                == "model_outcome_unknown"
            ),
            90,
        )
        time.sleep(3)
        assert len(provider.of("broken")) == 1
        # A model that this node does not have is nobody's to replace.
        halt(executor.proc)
        other = Executor(pool, provider)
        other.cfg["models"] = {"another": other.cfg["models"]["none"]}
        other.start()
        rid = pool.submit("plain elsewhere")
        until(
            lambda: (
                (pool.rpc("get", request_id=rid).get("last_step_error") or {}).get(
                    "code"
                )
                == "model_missing"
            ),
            60,
        )
        assert provider.of("plain elsewhere") == []


def stops(args):
    """Whatever ends a turn from outside also ends its container, and nothing follows."""
    provider = Provider().start()
    with deployment(args) as pool:
        open_pool(pool)
        executor = Executor(pool, provider, parallel_turns=2).start()

        def thinking(title):
            provider.hold.clear()
            rid = pool.submit(title)
            until(lambda: provider.of(title), 90)
            assert len(containers(pool)) == 1
            return rid

        def quiet(rid):
            until(lambda: containers(pool) == [], 20)
            before = pool.row(rid)["revision"]
            provider.hold.set()
            time.sleep(2)
            assert pool.row(rid)["revision"] == before, (
                "something was written afterwards"
            )

        rid = thinking("plain cancelled")
        pool.rpc("cancel", request_id=rid, command_id=uuid.uuid4().hex)
        quiet(rid)
        assert pool.row(rid)["status"] == "cancelled"
        # The deployment has moved on to another generation.
        rid = thinking("plain overtaken")
        pool.edit(
            "UPDATE runtime_record SET body=jsonb_set(body,'{round,generation}','\"next\"') "
            f"WHERE kind='request' AND key='{rid}'"
        )
        quiet(rid)
        assert pool.row(rid)["status"] == "waiting_agent"
        # The principal loses its access.
        rid = thinking("plain revoked")
        revoke(pool, "agent-7", "agent")
        quiet(rid)
        assert pool.row(rid)["status"] == "waiting_agent"
        assert executor.proc.poll() is None
    provider.hold.set()


def revoke(pool, principal, role):
    ask(
        pool,
        pool.tokens["admin"],
        "access.revoke",
        principal=principal,
        role=role,
        command_id=uuid.uuid4().hex,
        expected_epoch=1,
    )


def misses(args):
    """An executor whose position in the feed is archived takes the present one and goes on."""
    provider = Provider().start()
    with deployment(args, retention=retention.policy()) as pool:
        open_pool(pool)
        executor = Executor(pool, provider).start()
        assert note(pool, pool.submit("plain first")) == "done"
        os.kill(executor.proc.pid, signal.SIGSTOP)
        try:
            for _ in range(3):
                rid = pool.submit("plain cancelled")
                pool.rpc("cancel", request_id=rid, command_id=uuid.uuid4().hex)
                retention.gone(pool, rid)
        finally:
            os.kill(executor.proc.pid, signal.SIGCONT)
        until(lambda: "resync_required" in executor.said(), 60)
        assert note(pool, pool.submit("plain second")) == "done"
        time.sleep(11)
        assert executor.said().count("resync_required") == 1, executor.said()


def drains(args):
    """An executor that is asked to stop finishes its call, hands over, and leaves nothing."""
    provider = Provider().start()
    with deployment(args) as pool:
        open_pool(pool)
        first = Executor(pool, provider).start()
        provider.hold.clear()
        rid = pool.submit("twice")
        until(lambda: provider.of("twice"), 90)
        first.proc.terminate()
        time.sleep(1)
        assert first.proc.poll() is None, "the call under way has been paid for"
        second = Executor(pool, provider).start()
        provider.hold.set()
        first.proc.wait(timeout=60)
        assert first.proc.returncode == 0
        assert note(pool, rid) == "in two calls"
        assert len(provider.of("twice")) == 2, "each call was made once"
        assert "agent.yielded" in [e["type"] for e in pool.timeline(rid)]
        nothing_left(pool)
        halt(second.proc)


def order(args):
    """One request with a real model. It runs only when it is named, because it may cost money.

    DEVDESK_AGENT_MODEL is a private file with one entry of `models` (docs/runtime/agent-executor.md)
    including the credential and the prices. The budget of the role ends the order at one tenth of a
    unit of the currency, whatever the model does.
    """
    model = json.loads(Path(os.environ["DEVDESK_AGENT_MODEL"]).read_text())

    class Real:
        url = ""

    with governed(args, policy(budget=100_000, cost=20_000)) as pool:
        pool.cfg["agents"]["clerk"].update(
            max_turns=3,
            instructions="你是仓库领料员。按申请从库存领用零件，数量和零件以申请为准，"
            "领用成功后交付一句话说明。",
        )
        provisioned(pool).deliver()
        Executor(pool, Real, models={"none": model}).start()
        rid = pool.submit("领用 2 颗螺栓 stock.bolt，装配样机用")
        token = pool.tokens["approver"]
        asked = lambda: ask(pool, token, "approvals", request_id=rid)["items"]
        stopped = lambda: pool.row(rid)["status"] in ("completed", "failed")
        until(lambda: asked() or stopped(), 300)
        for item in asked():
            print("asked for", item["parameters"])
            decide = {k: item[k] for k in ("call", "digest")}
            where = {"request_id": rid, "round_id": pool.row(rid)["round"]["id"]}
            ask(pool, token, "agent.approve_tool", **where, **decide)
        row = pool.settled(rid, 300)
        for cost in costs(pool, rid):
            print("turn", cost["turn"], cost["counted"], "charge", cost.get("charge"))
        print(row["status"], row.get("result"), row.get("error"), balances(pool))
        assert row["status"] == "completed", pool.row(rid)["round"].get("decision")
        assert balances(pool)["stock.bolt"] == 8


CASES = {
    "completes": completes,
    "sealed": sealed,
    "asks": asks,
    "survives": survives,
    "refuses": refuses,
    "stops": stops,
    "misses": misses,
    "drains": drains,
}

if __name__ == "__main__":
    main(__doc__, {**CASES, "order": order} if "order" in sys.argv else CASES)
