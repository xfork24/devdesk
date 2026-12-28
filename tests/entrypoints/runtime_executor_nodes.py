"""The role `agent` on two Linux machines that systemd started, installed from the release files.

Each machine is a container with systemd, the units of scripts/domain/deploy, and the rootless
engine of the agents. Control is reached through TLS, as in a deployment, and so is the provider,
which is the stand-in of model_stand_in.py. One machine is lost in the middle of a turn.

    DEVDESK_NODE_HOST=LINUX_HOST runtime_executor_nodes.py [case...] --host H --out D

LINUX_HOST: the Host for the architecture of the Docker machine. Needs Docker with cgroup v2.
What it cannot show: a kernel of the distribution itself, AppArmor, a reboot, and x86_64 on arm64.
"""

import contextlib
import json
import os
import shutil
import subprocess
import tempfile
import time
import uuid
from pathlib import Path

from domain_runtime import ROOT, until
from model_stand_in import Provider
from runtime_executor import KEY, PRICES, Door, note, unresolved
from runtime_scenes import main
from runtime_tools_kit import ask, balances, deployment, provisioned

HERE = "host.docker.internal"
DEPLOY = "/opt/devdesk/scripts/domain/deploy"
ENGINE = "unix:///run/devdesk-agent-containers/engine.sock"
NODE = "devdesk-test/agent-node"
AGENT = "devdesk-test/agent"


def docker(*args, check=True, **options):
    done = subprocess.run(
        ["docker", *map(str, args)], capture_output=True, text=True, **options
    )
    assert not check or done.returncode == 0, (
        args,
        done.stdout[-800:],
        done.stderr[-1500:],
    )
    return done if not check else done.stdout.strip()


def images():
    build = ["build", "--quiet", "--tag"]
    docker(*build, NODE, ROOT / "tests/fixtures/deployment/agent-node")
    docker(*build, AGENT, ROOT / "scripts/domain/deploy/agent-image")


def certificate(root):
    """An authority of its own, as companies have them, and one certificate for this machine."""
    run = lambda *args: subprocess.run(args, check=True, capture_output=True, cwd=root)
    new = ["openssl", "req", "-newkey", "rsa:2048", "-nodes"]
    run(
        *new,
        "-x509",
        "-days",
        "2",
        "-subj",
        "/CN=test authority",
        "-addext",
        "basicConstraints=critical,CA:TRUE",
        "-keyout",
        "ca.key",
        "-out",
        "ca.pem",
    )
    run(*new, "-subj", f"/CN={HERE}", "-keyout", "key.pem", "-out", "csr.pem")
    (root / "names").write_text(
        f"subjectAltName=DNS:{HERE}\nbasicConstraints=CA:FALSE\n"
    )
    run(
        "openssl",
        "x509",
        "-req",
        "-in",
        "csr.pem",
        "-CA",
        "ca.pem",
        "-CAkey",
        "ca.key",
        "-CAcreateserial",
        "-days",
        "2",
        "-extfile",
        "names",
        "-out",
        "cert.pem",
    )
    return [root / "cert.pem", root / "key.pem"]


class Node:
    """One machine. `lost` takes it away as a power cut does."""

    def __init__(self, pool, release, door, provider, authority):
        self.name = f"side-agent-node-{uuid.uuid4().hex[:8]}"
        docker(
            "run",
            "--detach",
            "--privileged",
            "--cgroupns=private",
            "--name",
            self.name,
            "--add-host",
            f"{HERE}:host-gateway",
            "--tmpfs",
            "/run",
            "--tmpfs",
            "/tmp",
            "--volume",
            "/var/lib/devdesk-agent-containers",
            "--volume",
            "/var/lib/devdesk-containers",
            NODE,
        )
        pool.callback(self.remove)
        ready = lambda: self.sh(
            "systemctl", "is-system-running", check=False
        ).stdout.strip()
        until(lambda: ready() in ("running", "degraded"), 60)
        self.sh("mkdir", "-p", "/opt/release")
        docker("cp", f"{release}/.", f"{self.name}:/opt/release")
        self.sh("chown", "-R", "root:root", "/opt/release")
        self.sh("chmod", "-R", "go-w", "/opt/release")
        self.sh("/opt/release/scripts/domain/deploy/install.sh")
        docker("cp", authority, f"{self.name}:/etc/devdesk/ca.pem")
        self.sh("chmod", "644", "/etc/devdesk/ca.pem")
        saved = subprocess.Popen(["docker", "save", AGENT], stdout=subprocess.PIPE)
        self.sh("podman", "--url", ENGINE, "load", stdin=saved.stdout)
        assert saved.wait() == 0
        image = self.sh("podman", "--url", ENGINE, "images", "--no-trunc", "--quiet")
        self.write(
            "/etc/devdesk/agent.json", self.settings(pool, image, door, provider)
        )
        address = self.sh("getent", "ahostsv4", HERE).split()[0]
        self.write(
            "/etc/systemd/system/devdesk@agent.service.d/address.conf",
            f"[Service]\nIPAddressAllow={address}\n",
        )
        self.sh("systemctl", "daemon-reload")

    def settings(self, pool, image, door, provider):
        return json.dumps(
            {
                "controls": [f"https://{HERE}:{door.port}"],
                "control_ca": "/etc/devdesk/ca.pem",
                "token": pool.tokens["worker"],
                **pool.scope,
                "image": image.split()[0],
                "containers": {
                    "socket": ENGINE.removeprefix("unix://"),
                    "directory": "/var/lib/devdesk-agent/turns",
                },
                "models": {
                    "none": {
                        "endpoint": f"https://{HERE}:{provider.port}/v4",
                        "protocol": "openai-completions",
                        "name": "stand-in-1",
                        "credential": KEY,
                        "ca": "/etc/devdesk/ca.pem",
                        "context_window": 32000,
                        "max_output_tokens": 2000,
                        "prices": PRICES,
                    }
                },
            }
        )

    def sh(self, *command, check=True, **options):
        options.setdefault("stdin", subprocess.DEVNULL)
        return docker(
            "exec", "--interactive", self.name, *command, check=check, **options
        )

    def write(self, path, text):
        script = f"umask 077; mkdir -p $(dirname {path}); cat > {path}"
        done = subprocess.run(
            ["docker", "exec", "--interactive", self.name, "sh", "-c", script],
            input=text,
            text=True,
            capture_output=True,
        )
        assert done.returncode == 0, done.stderr

    def start(self):
        began = self.sh("systemctl", "start", "devdesk@agent", check=False)
        assert began.returncode == 0, (began.stderr, self.log())
        return self

    def log(self):
        command = "journalctl --unit devdesk@agent --no-pager --output cat".split()
        return self.sh(*command, check=False).stdout

    def turns(self):
        listed = [
            "podman",
            "--url",
            ENGINE,
            "ps",
            "--quiet",
            "--filter",
            "name=devdesk-agent-",
        ]
        return self.sh(*listed).split()

    def lost(self):
        docker("kill", self.name)

    def remove(self):
        docker("rm", "--force", "--volumes", self.name, check=False)


@contextlib.contextmanager
def machines(args, count=2):
    images()
    with (
        tempfile.TemporaryDirectory(prefix="devdesk-node-") as place,
        deployment(args) as pool,
    ):
        root = Path(place)
        release = root / "release"
        shutil.copytree(
            ROOT / "scripts/domain/deploy",
            release / "scripts/domain/deploy",
            ignore=shutil.ignore_patterns("__pycache__"),
        )
        shutil.copy(os.environ["DEVDESK_NODE_HOST"], release / "devdesk-host")
        (release / "devdesk-host").chmod(0o755)
        pair = certificate(root)
        provider = Provider(certificate=pair).start()
        pool.cfg["agents"]["clerk"]["grant_ms"] = 40_000
        provisioned(pool).deliver()
        door = Door(pool, certificate=pair)
        nodes = [
            Node(pool, release, door, provider, root / "ca.pem") for _ in range(count)
        ]
        try:
            yield pool, provider, nodes
        finally:
            for index, node in enumerate(nodes):
                (args.out / f"node-{index}.log").write_text(node.log())


def installed(args):
    """What the operator does on one machine, and what the machine then keeps apart."""
    with machines(args, count=1) as (pool, provider, [node]):
        checked = node.sh(f"{DEPLOY}/check-node.py", "--role", "agent", check=False)
        print(checked.stdout)
        assert checked.returncode == 0, checked.stdout
        assert provider.calls == []
        node.start()
        assert note(pool, pool.submit("look around")) == "seen"
        # Whoever is not the executor reaches neither its configuration nor its engine.
        for account in (
            "devdesk-runtime",
            "devdesk-control",
            "devdesk-agent-containers",
        ):
            read = node.sh(
                "runuser",
                "-u",
                account,
                "--",
                "cat",
                "/etc/devdesk/agent.json",
                check=False,
            )
            assert read.returncode != 0
        for account, engine in (
            ("devdesk-runtime", ENGINE),
            ("devdesk-agent", "unix:///run/devdesk-containers/engine.sock"),
        ):
            reached = node.sh(
                "runuser",
                "-u",
                account,
                "--",
                "podman",
                "--url",
                engine,
                "ps",
                check=False,
            )
            assert reached.returncode != 0, (account, engine)
        # What a turn runs in, seen from outside while the model works.
        provider.hold.clear()
        rid = pool.submit("plain")
        [turn] = until(node.turns, 60)
        about = json.loads(node.sh("podman", "--url", ENGINE, "inspect", turn))[0]
        assert about["HostConfig"]["NetworkMode"] == "none" and about["Mounts"] == []
        assert about["Config"]["User"] == "65534:65534"
        shown = node.sh(
            "podman",
            "--url",
            ENGINE,
            "exec",
            turn,
            "sh",
            "-c",
            "cat /proc/*/environ /proc/*/cmdline /state/pi/models.json",
        )
        assert KEY not in shown and pool.tokens["worker"] not in shown
        provider.hold.set()
        assert note(pool, rid) == "done"
        node.sh("systemctl", "stop", "devdesk@agent")
        assert node.turns() == []
        log = node.log()
        for word in (KEY, pool.tokens["worker"], "look around"):
            assert word not in log, word


def survives(args):
    """Two machines share the turns. One of them is gone in the middle of a turn."""
    with machines(args) as (pool, provider, [first, second]):
        first.start()
        assert note(pool, pool.submit("plain")) == "done"
        # Lost before any call has left: the other machine carries it out, with nobody attending.
        early = pool.submit("issue 2")
        until(lambda: pool.row(early).get("round", {}).get("grant"), 60)
        first.lost()
        assert provider.of("issue 2") == [], (
            "the machine was lost too late for this case"
        )
        second.start()
        token = pool.tokens["approver"]
        [item] = until(
            lambda: ask(pool, token, "approvals", request_id=early)["items"], 120
        )
        round_ = pool.row(early)["round"]
        ask(
            pool,
            token,
            "agent.approve_tool",
            request_id=early,
            round_id=round_["id"],
            call=item["call"],
            digest=item["digest"],
        )
        assert note(pool, early) == "issued"
        assert balances(pool)["stock.bolt"] == 8
        assert "agent.resumed" in [e["type"] for e in pool.timeline(early)]
        # Lost while the model works: nobody pays a second time without being asked.
        provider.hold.clear()
        late = pool.submit("plain late")
        until(lambda: provider.of("plain late"), 60)
        second.lost()
        provider.hold.set()
        docker("start", first.name)
        up = lambda: first.sh(
            "systemctl", "is-active", "devdesk@agent.service", check=False
        )
        until(lambda: "active" == up().stdout.strip() or first.start(), 120)
        until(lambda: unresolved(pool, late), 90)
        assert note(pool, pool.submit("plain other")) == "done"
        time.sleep(3)
        assert len(provider.of("plain late")) == 1
        assert first.turns() == []


CASES = {"installed": installed, "survives": survives}

if __name__ == "__main__":
    main(__doc__, CASES)
