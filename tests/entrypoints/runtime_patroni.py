"""A real high-availability database: etcd and PostgreSQL servers under Patroni, one container each.

The image is built once from tests/fixtures/deployment/database-ha and used by nothing else. Every
container, volume and network goes away with the context manager.
"""

import contextlib
import json
import secrets
import subprocess
import urllib.error
import urllib.request
import uuid

import domain_runtime
from domain_runtime import DATABASE, ROOT, lease, port, until

IMAGE = "devdesk/database-ha:test"
RECIPE = ROOT / "tests/fixtures/deployment/database-ha"
# What Patroni ships as its defaults. A failover takes at least the time to live of the lock.
TIMES = {"ttl": 30, "loop_wait": 10, "retry_timeout": 10}


def docker(*args, check=True, timeout=120, **options):
    done = subprocess.run(
        ["docker", *args],
        capture_output=True,
        text=True,
        check=False,
        timeout=timeout,
        **options,
    )
    if check and done.returncode:
        raise AssertionError((args[:3], done.stderr[-2000:]))
    return done.stdout.strip()


def image():
    if docker("images", "-q", IMAGE):
        return
    docker("build", "-q", "-t", IMAGE, str(RECIPE), timeout=1800)


def ask(url, method="GET", body=None, timeout=3):
    """Status and body. `None`: nobody answers."""
    data = None if body is None else json.dumps(body).encode()
    request = urllib.request.Request(url, data=data, method=method)
    request.add_header("Content-Type", "application/json")
    try:
        with urllib.request.urlopen(request, timeout=timeout) as answer:
            text, status = answer.read().decode(), answer.status
    except urllib.error.HTTPError as error:
        text, status = error.read().decode(), error.code
    except OSError:
        return None, None
    with contextlib.suppress(ValueError):
        return status, json.loads(text)
    return status, text


class Node:
    """One server with its Patroni."""

    def __init__(self, cluster, name):
        self.cluster = cluster
        self.name = name
        self.container = f"{cluster.name}-{self.name}"
        self.sql_port, self.api_port = port(), port()

    @property
    def api(self):
        return f"http://127.0.0.1:{self.api_port}"

    def settings(self, rules):
        login = {
            "superuser": {"username": "postgres", "password": self.cluster.secret},
            "replication": {"username": "replicator", "password": self.cluster.secret},
            "rewind": {"username": "rewinder", "password": self.cluster.secret},
        }
        return {
            "scope": self.cluster.name,
            "name": self.name,
            "restapi": {
                "listen": "0.0.0.0:8008",
                "connect_address": f"{self.container}:8008",
            },
            "etcd3": {"hosts": f"{self.cluster.etcd}:2379"},
            "bootstrap": {
                "dcs": {
                    **self.cluster.times,
                    "synchronous_mode": True,
                    "synchronous_mode_strict": True,
                    **rules,
                    "postgresql": {"use_pg_rewind": True, "use_slots": True},
                },
                "initdb": [{"encoding": "UTF8"}, "data-checksums"],
            },
            "postgresql": {
                "listen": "0.0.0.0:5432",
                "connect_address": f"{self.container}:5432",
                "data_dir": "/var/lib/postgresql/data/node",
                "authentication": login,
                "pg_hba": [
                    "local all all trust",
                    "host replication replicator all scram-sha-256",
                    "host all all all scram-sha-256",
                ],
                "parameters": {"unix_socket_directories": "/tmp"},
            },
        }

    def start(self, rules):
        run = 'umask 077; printf %s "$SETTINGS" > /tmp/patroni.yml; exec patroni /tmp/patroni.yml'
        docker(
            *["run", "-d", "--name", self.container, "--network", self.cluster.name],
            *self.cluster.resources.enter_context(lease("patroni", DATABASE)),
            *["-p", f"127.0.0.1:{self.sql_port}:5432"],
            *["-p", f"127.0.0.1:{self.api_port}:8008"],
            *["-e", f"SETTINGS={json.dumps(self.settings(rules))}"],
            *[IMAGE, "sh", "-c", run],
        )

    def exec(self, *command, check=True, **options):
        return docker("exec", "-i", self.container, *command, check=check, **options)

    def sql(self, text, database="postgres"):
        ready = [*self.psql(database), "-X", "-Atq", "-v", "ON_ERROR_STOP=1"]
        return docker(*ready[1:], input=text, timeout=40)

    def psql(self, database="postgres"):
        """The command of the owner on this server."""
        inside = ["psql", "-h", "/tmp", "-U", "postgres", "-d", database]
        return ["docker", "exec", "-i", self.container, *inside]

    def state(self):
        return ask(self.api + "/patroni")[1] or {}

    def leads(self):
        return ask(self.api + "/leader")[0] == 200

    def kill(self):
        """The machine is gone at once, with its Patroni."""
        docker("kill", self.container)

    def back(self):
        docker("start", self.container)

    def freeze(self, on=True):
        """The Patroni of this server stands still. Its PostgreSQL goes on and knows nothing."""
        signal = "STOP" if on else "CONT"
        # Its first process takes this signal only from outside, the others belong to it.
        docker("kill", "--signal", signal, self.container)
        self.exec("sh", "-c", f"kill -{signal} $(pgrep -f '[b]in/patroni' | grep -vx 1)")


class Cluster:
    def __init__(self, count, rules, prefix, times):
        self.resources = contextlib.ExitStack()
        self.name = "ha-" + uuid.uuid4().hex[:12]
        self.etcd = self.name + "-etcd"
        self.secret = secrets.token_hex(24)
        self.times = {**TIMES, **times}
        self.rules = rules
        self.nodes = [Node(self, f"{prefix}{n + 1}") for n in range(count)]

    def start(self):
        docker("network", "create", self.name)
        docker(
            *["run", "-d", "--name", self.etcd, "--network", self.name],
            *self.resources.enter_context(lease("etcd", DATABASE)),
            *["--tmpfs", "/tmp/etcd:uid=70,mode=700", IMAGE, "etcd"],
            *["--data-dir", "/tmp/etcd", "--listen-client-urls", "http://0.0.0.0:2379"],
            *["--advertise-client-urls", f"http://{self.etcd}:2379"],
        )
        for node in self.nodes:
            node.start(self.rules)
        self.settled(120)

    def stop(self):
        self.resources.close()
        docker("network", "rm", self.name, check=False)

    def address(self, user="postgres", password=None, nodes=None):
        hosts = ",".join(f"127.0.0.1:{n.sql_port}" for n in nodes or self.nodes)
        return f"postgresql://{user}:{password or self.secret}@{hosts}/postgres"

    def durability(self):
        return {
            "system_id": self.leader().state()["database_system_identifier"],
            "manager": {
                "kind": "patroni",
                "cluster": self.name,
                "members": [node.api for node in self.nodes],
            },
        }

    def leader(self):
        return next((node for node in self.nodes if node.leads()), None)

    def standbys(self):
        """The names in the /sync key of Patroni."""
        for node in self.nodes:
            status, seen = ask(node.api + "/cluster")
            if status == 200:
                rows = [m for m in seen["members"] if m["role"] == "sync_standby"]
                return [m["name"] for m in rows if m["state"] == "streaming"]
        return []

    def named(self, name):
        return next(node for node in self.nodes if node.name == name)

    def settled(self, seconds=90):
        """The leader, once a synchronous standby follows it."""

        def ready():
            leader = self.leader()
            return leader if leader and self.standbys() else None

        try:
            return until(ready, seconds)
        except AssertionError:
            for node in self.nodes:
                print(node.name, node.state(), docker("logs", "--tail", "30", node.container))
            raise

    def change(self, **rules):
        """Changes the rules of the manager while it runs."""
        node = self.leader() or self.nodes[0]
        status, answer = ask(node.api + "/config", "PATCH", rules)
        assert status == 200, answer

    def sql(self, text):
        return self.leader().sql(text)


@contextlib.contextmanager
def cluster(count=3, rules=None, prefix="pg-", **times):
    """`prefix` of the server names. With a hyphen PostgreSQL quotes them."""
    image()
    made = Cluster(count, rules or {}, prefix, times)
    try:
        made.start()
        yield made
    finally:
        made.stop()


@contextlib.contextmanager
def infrastructure(root, **options):
    """Like `domain_runtime.infrastructure`, on such a database. Yields the cluster too."""
    with (
        domain_runtime.infrastructure(root) as (name, cfg),
        cluster(**options) as database,
    ):
        # Only its object store is wanted.
        docker("rm", "-f", "-v", name)
        yield database, dict(cfg, database=database.address())
