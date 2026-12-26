"""Operator-side, single-writer macOS release controller. No commands from model output."""

import argparse
import contextlib
import fcntl
import hashlib
import http.cookiejar
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
import urllib.request
import uuid
from pathlib import Path


def require(ok, message):
    if not ok:
        raise ValueError(message)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def git(repo, *args):
    return subprocess.check_output(["git", "-C", repo, *args], text=True)


def atomic(path, value):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as f:
        f.write(
            json.dumps(
                value, ensure_ascii=False, sort_keys=True, separators=(",", ":")
            ).encode()
        )
        f.flush()
        os.fsync(f.fileno())
    os.replace(f.name, path)
    fd = os.open(path.parent, os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


HERE = Path(__file__).resolve().parent
ATTEST = HERE / "platform-release.mjs"


def read(path):
    return json.loads(path.read_bytes())


def fingerprint(value):
    return sha(
        json.dumps(
            value, ensure_ascii=False, sort_keys=True, separators=(",", ":")
        ).encode()
    )


def digest(path):
    with path.open("rb") as src:
        return hashlib.file_digest(src, "sha256").hexdigest()


def tree(directory):
    files = {}
    for f in sorted(directory.rglob("*")):
        require(not f.is_symlink(), "Unexpected link in release content")
        if f.is_file():
            files[str(f.relative_to(directory))] = digest(f)
    require(files, "Empty component")
    return fingerprint(files)


def dataset(data):
    marker = data / "core/.devdesk-dataset"
    info = data.stat()
    return fingerprint([str(data), info.st_dev, info.st_ino, digest(marker)])


def process(port):
    raw = subprocess.run(
        ["/usr/sbin/lsof", "-nP", "-iTCP:" + str(port), "-sTCP:LISTEN", "-Fp"],
        check=False,
        capture_output=True,
        text=True,
    )
    pids = {int(l[1:]) for l in raw.stdout.splitlines() if l.startswith("p")}
    require(len(pids) <= 1 and raw.returncode in (0, 1), "Unknown listener")
    return next(iter(pids), None)


def private(directory):
    directory.mkdir(parents=True, mode=0o700, exist_ok=True)
    require(
        directory.resolve() == directory
        and directory.stat().st_uid == os.getuid()
        and not directory.stat().st_mode & 0o077,
        "Private absolute operator directory required",
    )


class Api:
    def __init__(self, port, token=None):
        self.origin = f"http://127.0.0.1:{port}"
        self.http = urllib.request.build_opener(
            urllib.request.ProxyHandler({}),
            urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()),
        )
        path = Path.home() / ".devdesk-host-auth" / f"{port}.token"
        self.request("/session", {"access_token": token or path.read_text().strip()})

    def request(self, path, body=None):
        data = None if body is None else json.dumps(body).encode()
        req = urllib.request.Request(
            self.origin + path,
            data,
            {"Content-Type": "application/json", "Origin": self.origin},
        )
        with self.http.open(req, timeout=30) as reply:
            require(reply.url == self.origin + path, "Unexpected redirect")
            raw = reply.read()
            return json.loads(raw) if raw else {}

    def rpc(self, method, **params):
        msg = str(uuid.uuid4())
        out = self.request(
            "/rpc", {"jsonrpc": "2.0", "id": msg, "method": method, "params": params}
        )
        require(
            out.get("id") == msg and "result" in out,
            method + " refused: " + str(out.get("error", {}).get("message", ""))[:200],
        )
        return out["result"]

    def capabilities(self):
        caps = self.request("/capabilities?detail=1")
        require(
            caps["lifecycle"]["status"] == "ready" and not caps["setup_required"],
            "Host not ready",
        )
        return caps


def binding_epoch(api, digest):
    matches = [
        d["epoch"]
        for d in api.rpc("query.domain.active")["domains"]
        if d["active"]["digest"] == digest
    ]
    require(len(matches) == 1, "Missing or ambiguous package binding")
    return matches[0]


def work(api, g):
    require(
        binding_epoch(api, g["drafts"]["digest"]) == g["epoch"],
        "Package binding changed",
    )
    scope = {"project_id": g["project"], "domain_epoch": g["epoch"]}
    w = api.rpc("query.workspace", limit=1, **scope)
    c = api.rpc("query.project_configuration", **scope)["configuration"]
    require(
        w["repository_ready"]
        and w["configuration_ready"]
        and w["execution_mode"] == "live",
        "Project not ready",
    )
    require(
        w["active_project"]["workspace_definition"] == g["destination"]
        and c["id"] == g["configuration"]
        and c["data"]["standard_ref"] == g["standard"]
        and c["data"]["workflow_ref"] == g["workflow"]
        and c["data"]["test_configuration"]["regression"]
        and fingerprint(c["data"]) == g["settings_digest"],
        "Project revision changed",
    )
    return bound_projects(api, g)


def bound_projects(api, g):
    domains = api.rpc("query.domain.services")["domains"]
    require(
        any(
            d["domain"] == "software-development"
            and d["package"]["digest"] == g["drafts"]["digest"]
            and any(
                p["project_id"] == g["project"] and p["current"] for p in d["projects"]
            )
            for d in domains
        ),
        "Package or project changed",
    )
    return sorted(
        (
            d["domain"],
            d["package"]["digest"],
            sorted(p["project_id"] for p in d["projects"]),
        )
        for d in domains
    )


def verify_delivery(g, req, summary):
    record = summary["record"]
    state = record["data"]
    require(
        summary["project_id"] == g["project"] == req["project"]
        and record["id"] == req["execution"] == state["root_instance_id"]
        and state["owner_id"] == req["entity"],
        "Wrong work",
    )
    require(
        state["workflow_ref"] == g["workflow"]
        and state["status"] == "completed"
        and not state["paused"]
        and not state["cancel_requested"],
        "Awaiting formal completion",
    )
    d = summary.get("delivery") or {}
    require(
        d.get("instance_id") == req["execution"]
        and d.get("owner_id") == req["entity"]
        and d.get("merged") is True
        and d.get("synchronized") is True,
        "Missing verified merge or sync",
    )
    require(
        re.fullmatch("[0-9a-f]{40}", d.get("merged_revision", "")), "Invalid revision"
    )
    dest = g["destination"]
    require(
        d["pull_request_url"]
        == f"https://github.com/{dest['repository']}/pull/{d['pull_request_number']}",
        "Wrong delivery destination",
    )
    return d["merged_revision"]


def remote_head(g):
    d = g["destination"]
    branch = "refs/heads/" + d["mainline"]
    repo = d["repository"]
    require(
        re.fullmatch("[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repo)
        and d["mainline"] not in ("main", "master"),
        "Only a dedicated authorized target may be used",
    )
    out = subprocess.check_output(
        ["git", "ls-remote", "--exit-code", "git@github.com:" + repo + ".git", branch],
        timeout=45,
        text=True,
    ).split()
    require(len(out) == 2 and out[1] == branch, "Unresolved target")
    return out[0]


def exclusive(path, body):
    with path.open("x") as f:
        json.dump(body, f)
        f.flush()
        os.fsync(f.fileno())
    fd = os.open(path.parent, os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def serving(runtime, port, data, binary):
    pid = process(port)
    require(pid, "Listener absent")
    exe = runtime / "devdesk-host"
    require(digest(exe) == binary, "Executable mismatch")
    live = subprocess.check_output(
        ["/usr/sbin/lsof", "-a", "-p", str(pid), "-d", "txt", "-Fn"], text=True
    ).splitlines()
    require("n" + str(exe) in live, "Unexpected process")
    locks = subprocess.check_output(
        [
            "/usr/sbin/lsof",
            "-a",
            "-p",
            str(pid),
            "-Fn",
            str(data / "core/.devdesk.lock"),
        ],
        text=True,
    )
    require(str(data / "core/.devdesk.lock") in locks, "Dataset mismatch")
    return pid


def no_active_services(data):
    path = data / "core/domain-services.sqlite3"
    if not path.exists():
        return
    # A live WAL must be read as a live database. Without a WAL SQLite may
    # require write access to create its reader files.
    with contextlib.closing(
        sqlite3.connect(path.as_uri() + "?mode=rw", uri=True)
    ) as db:
        db.execute("PRAGMA query_only=ON")
        require(
            not db.execute(
                "SELECT 1 FROM requests WHERE status IN ('running','queued','cancelling','needs_reconciliation') LIMIT 1"
            ).fetchone(),
            "Service work is still running",
        )


def cancelled_export(db, project, recovery):
    """Check an explicitly named pre-start incident during a corrective restart."""

    def record(kind, key):
        row = db.execute(
            "SELECT data FROM governance_records WHERE type=? AND id=?", (kind, key)
        ).fetchone()
        require(row, "Missing incident evidence")
        return json.loads(row[0])

    op = str(uuid.UUID(recovery["execution"]))
    decision = record("workflow_reconciliation", recovery["request"])
    workflow = record("workflow_instance", decision["instance_id"])
    call = record("platform_call", op)
    require(
        decision["actor"]["kind"] == "human"
        and decision["resolution"] == "not_applied"
        and decision["status"] == "unresolved"
        and decision["evidence"]
        and decision["execution_id"] == op
        and workflow["cancel_requested"] is True
        and workflow["project_id"] == project.name
        and workflow["status"] == "needs_reconciliation"
        and call["request"]["instance_id"] == decision["instance_id"]
        and call["request"]["execution_id"] == op
        and call["cancel_requested"] is True
        and call["status"] == "needs_reconciliation"
        and call["handler"] == "tests.project",
        "Only a cancelled, reviewed export can be transferred",
    )
    job = project / "execution/tests" / op
    require(job.resolve() == job, "Unexpected incident path")
    for name in ("job.json", "export-intent.json", "export-manifest.json"):
        source = job / name
        require(
            source.is_file()
            and not source.is_symlink()
            and digest(source) == recovery[name],
            "Changed incident evidence",
        )
    stop = job / "cancelled.json"
    if os.path.lexists(stop):
        require(stop.is_file() and not stop.is_symlink(), "Invalid stop evidence")
        proof = read(stop)
        require(
            proof.get("operation_id") == op
            and proof.get("phase") == "proved"
            and proof.get("writer_revoked") is True,
            "Unverified stop",
        )
    require(
        read(job / "job.json")["start_dispatched"] is False
        and read(job / "export-intent.json")["project_id"] == project.name
        and all(
            not os.path.lexists(job / name)
            for name in (
                "result.json",
                "work",
                "state",
                "reporter.mjs",
                "export-receipt.json",
            )
        ),
        "Test may have started",
    )
    ids = subprocess.check_output(
        ["docker", "ps", "-aq", "--filter", "name=" + op], timeout=15
    )
    require(not ids.strip(), "Test container exists")
    return op


def no_active_work(data, recovery=None):
    """Read only live ledgers. Cached feature replicas have no admission authority."""
    no_active_services(data)
    global_db = data / "core/conversations/global/project.sqlite3"
    projects = [global_db, *data.glob("*/projects/*/project.sqlite3")]
    for path in projects:
        require(
            path.resolve() == path and path.is_file(), "Unexpected project database"
        )
        with contextlib.closing(
            sqlite3.connect(path.as_uri() + "?mode=rw", uri=True)
        ) as db:
            db.execute("PRAGMA query_only=ON")
            db.execute("BEGIN")
            for table, where in (
                ("turns", "status IN ('dispatching','running','needs_reconciliation')"),
                (
                    "extension_operations",
                    "runnable OR blocking OR review_required OR status IN ('dispatched','needs_reconciliation')",
                ),
                (
                    "workflow_display_steps",
                    "json_extract(data,'$.status') IN ('running','needs_reconciliation')",
                ),
            ):
                if (
                    table == "workflow_display_steps"
                    and recovery
                    and path.parent.name == recovery["project"]
                ):
                    pending = db.execute(
                        f"SELECT data FROM {table} WHERE {where}"
                    ).fetchall()
                    if pending:
                        require(len(pending) == 1, "Other steps are still active")
                        row = json.loads(pending[0][0])
                        require(
                            row["status"] == "needs_reconciliation"
                            and row["id"]
                            == cancelled_export(db, path.parent, recovery),
                            "Unexpected pending operation",
                        )
                        continue
                require(
                    not db.execute(
                        f"SELECT 1 FROM {table} WHERE {where} LIMIT 1"
                    ).fetchone(),
                    f"Active or uncertain {table} in {path.parent.name}",
                )


def rehearse(binary, web, case=None):
    """Run signed build on a disposable, freshly initialized dataset."""
    with tempfile.TemporaryDirectory() as temp:
        token = uuid.uuid4().hex + uuid.uuid4().hex
        env = {
            k: os.environ[k]
            for k in ("HOME", "USER", "PATH", "TMPDIR", "LANG")
            if k in os.environ
        }
        env["DEVDESK_ACCESS_TOKEN"] = token
        with subprocess.Popen(
            [binary, "--port", "0", "--data", temp, "--web-dir", web],
            cwd=temp,
            env=env,
            stdout=subprocess.PIPE,
            text=True,
        ) as proc:
            try:
                address = next(
                    line.strip().rstrip("/")
                    for line in proc.stdout
                    if line.startswith("http://")
                )
                require(
                    re.fullmatch("http://127[.]0[.]0[.]1:[0-9]+", address),
                    "Unexpected trial endpoint",
                )
                api = Api(int(address.rsplit(":", 1)[1]), token)
                for _ in range(180):
                    try:
                        caps = api.capabilities()
                        break
                    except (ValueError, OSError):
                        time.sleep(0.5)
                else:
                    raise RuntimeError("Trial failed")
                require(
                    "capability.execute" in caps["discovery"]["handlers"],
                    "Assistant not discoverable",
                )
                if case:
                    check_case(caps, case)
                with api.http.open(address + "/", timeout=10) as page:
                    require(
                        sha(page.read()) == digest(web / "index.html"),
                        "Trial Web mismatch",
                    )
                api.request("/drain", {"instance_id": caps["lifecycle"]["instance_id"]})
                require(proc.wait(timeout=30) == 0, "Trial drain failed")
            finally:
                if proc.poll() is None:
                    proc.terminate()


class Supervisor:
    def __init__(self, root):
        private(root)
        self.root = root
        self.queue = root / "queue"
        private(self.queue)
        self.r = read(root / "recipe.json")
        self.port = self.r["port"]
        self.data = Path(self.r["data"])
        self.runtime = (
            Path.home()
            / "Library/Application Support/DevDesk/runtime"
            / sha(os.fsencode(f"data:{self.data}"))
        )
        self.g = read(self.queue / "authority.json")
        require(
            self.data.resolve() == self.data
            and self.r["dataset"] == dataset(self.data) == self.g["target"]["dataset"]
            and self.port == self.g["target"]["port"],
            "Wrong host target",
        )
        require(self.r["authority"] == fingerprint(self.g), "Authority changed")
        require(
            self.r["launcher_digest"] == digest(Path(self.r["launcher"])),
            "Launcher drift",
        )
        self.packages = Path(self.r["packages"])
        require(
            tree(self.packages) == self.r["packages_digest"], "Domain assets changed"
        )

    def check_request(self, api, operation):
        require(re.fullmatch("[a-f0-9]{64}", operation), "Invalid operation")
        req = read(self.queue / (operation + ".request"))
        intent = read(self.queue / (operation + ".intent"))
        require(
            req == dict(intent, execution=req["execution"])
            and req["id"] == operation
            and req["authority"] == self.r["authority"]
            and req["target"] == self.g["target"]
            and all(
                req[k] == self.g[k]
                for k in ("configuration", "operator", "project", "epoch")
            ),
            "Invalid authority or request",
        )
        session = api.rpc("query.session", scope="global", id=req["session"], limit=500)
        require(
            any(
                t["id"] == req["turn"]
                and t["status"] == "completed"
                and t["session_id"] == req["session"]
                and t["input"] == "/approve " + operation
                for t in session["turns"]
            ),
            "Wait for the requesting turn",
        )
        summary = api.rpc(
            "query.workflow_management_summary",
            project_id=req["project"],
            domain_epoch=req["epoch"],
            id=req["execution"],
        )
        return req, summary

    def pin(self, operation, api):
        require(self.g["expires"] > time.time() * 1000, "Expired authorization")
        work(api, self.g)
        if operation == "bootstrap":
            require(
                not (self.root / "bootstrap" / "intent").exists(),
                "Bootstrap already claimed",
            )
            return self.r["bootstrap"]
        req, summary = self.check_request(api, operation)
        revision = verify_delivery(self.g, req, summary)
        dest = self.g["destination"]
        # Recheck the hosted merge independently of the workflow projection.
        pr = summary["delivery"]
        slug = dest["repository"]
        cred = subprocess.run(
            ["git", "credential", "fill"],
            text=True,
            capture_output=True,
            check=True,
            input="protocol=https\nhost=github.com\n\n",
            env={**os.environ, "GIT_TERMINAL_PROMPT": "0"},
        )
        auth = dict(
            line.split("=", 1) for line in cred.stdout.splitlines() if "=" in line
        )
        actual = json.loads(
            subprocess.check_output(
                ["gh", "api", f"repos/{slug}/pulls/{int(pr['pull_request_number'])}"],
                env={**os.environ, "GH_TOKEN": auth["password"]},
                timeout=30,
            )
        )
        require(
            actual["merged"]
            and actual["merge_commit_sha"] == revision
            and actual["head"]["sha"] == pr["candidate_revision"]
            and actual["head"]["ref"] == pr["head_branch"]
            and actual["base"]["repo"]["full_name"] == slug
            and actual["base"]["ref"] == dest["mainline"],
            "Hosted merge differs",
        )
        return revision

    def build(self, operation, approved_source, key):
        """Build only a reviewed pinned source. Use the operator's toolchain and signer."""
        revision = self.pin(operation, Api(self.port))
        require(
            revision == approved_source == remote_head(self.g),
            "Unreviewed source revision",
        )
        folder = self.root / operation
        private(folder)
        require(not (folder / "intent").exists(), "Already claimed")
        src = folder / "checkout"
        build = folder / "build"
        require(
            not src.exists() and not build.exists(), "New build directories required"
        )
        dest = self.g["destination"]
        subprocess.run(
            [
                "git",
                "clone",
                "--no-local",
                "--single-branch",
                "--branch",
                dest["mainline"],
                "git@github.com:" + dest["repository"] + ".git",
                src,
            ],
            check=True,
        )
        require(
            git(src, "rev-parse", "HEAD").strip() == revision,
            "Remote changed during clone",
        )
        env = {
            k: v
            for k, v in os.environ.items()
            if k in ("PATH", "HOME", "LANG", "USER", "TMPDIR", "SHELL")
        }
        env["CARGO_TARGET_DIR"] = str(build)
        with (folder / "build.log").open("xb") as log:
            for argv in (
                [
                    "cargo",
                    "build",
                    "--release",
                    "--offline",
                    "--locked",
                    "-p",
                    "devdesk-host",
                ],
                [
                    "npm",
                    "--prefix",
                    "web",
                    "ci",
                    "--offline",
                    "--ignore-scripts",
                    "--no-audit",
                ],
                ["npm", "--prefix", "web", "run", "build:core"],
            ):
                subprocess.run(
                    argv,
                    cwd=src,
                    env=env,
                    stdout=log,
                    stderr=log,
                    check=True,
                    timeout=3600,
                )
        binary = build / "release/devdesk-host"
        subprocess.run(
            [HERE.parent / "platform/macos/sign-macos.sh", binary], check=True, env=env
        )
        return self.stage(operation, src, binary, key, from_build=True)

    def stage(self, operation, checkout, binary, key, *, from_build=False):
        require(
            operation == "bootstrap" or from_build,
            "Formal deliveries require a reviewed source build",
        )
        api = Api(self.port)
        revision = self.pin(operation, api)
        require(
            remote_head(self.g) == revision,
            "Target must match the synchronized revision",
        )
        require(
            git(checkout, "rev-parse", "HEAD").strip() == revision
            and not git(checkout, "status", "--porcelain", "--untracked-files=normal"),
            "Clean checkout required",
        )
        rehearse(
            binary,
            checkout / "web/dist/core",
            None if operation == "bootstrap" else self.r["acceptance"],
        )
        folder = self.root / operation
        private(folder)
        require(not (folder / "intent").exists(), "Already claimed")
        require(
            not key.resolve().is_relative_to(self.root)
            and not key.is_symlink()
            and key.is_file()
            and key.stat().st_uid == os.getuid()
            and not key.stat().st_mode & 0o077,
            "Keep publisher key outside the deployment",
        )
        src = folder / "candidate"
        src.mkdir(mode=0o700)
        artifact = src / "devdesk-host"
        shutil.copy2(binary, artifact)
        shutil.copytree(checkout / "web/dist/core", src / "web")
        subprocess.run(
            ["/usr/bin/codesign", "--verify", "--strict", artifact], check=True
        )
        proof = json.loads(
            subprocess.check_output(["node", ATTEST, "attest", artifact, key, revision])
        )
        require(proof["publisher_key"] == self.r["publisher_key"], "Unexpected signer")
        prev = folder / "previous"
        prev.mkdir(mode=0o700)
        shutil.copy2(self.runtime / "devdesk-host", prev / "devdesk-host")
        old = (
            read(self.root / "current.json")
            if (self.root / "current.json").exists()
            else self.r["previous"]
        )
        require(
            digest(prev / "devdesk-host") == old["binary"]
            and tree(Path(old["web"])) == old["web_digest"],
            "Baseline changed",
        )
        shutil.copytree(old["web"], prev / "web")
        pid = serving(self.runtime, self.port, self.data, old["binary"])
        instance = api.capabilities()["lifecycle"]["instance_id"]
        req = (
            None
            if operation == "bootstrap"
            else read(self.queue / (operation + ".request"))
        )
        plan = {
            "id": operation,
            "pid": pid,
            "instance": instance,
            "recipe": fingerprint(self.r),
            "source": revision,
            "previous": old["binary"],
            "previous_web": old["web_digest"],
            "web": tree(src / "web"),
            "binary": proof["identity"],
            "request": req,
            "projects": work(api, self.g),
            "deadline": min(self.g["expires"], int(time.time() * 1000) + 1800000),
        }
        exclusive(folder / "plan.json", plan)
        return {"plan": plan, "approval": fingerprint(plan)}

    def check_files(self, folder, plan):
        require(
            fingerprint(self.r) == plan["recipe"] and folder.name == plan["id"],
            "Changed recipe",
        )
        prev = folder / "previous"
        src = folder / "candidate"
        require(
            tree(prev / "web") == plan["previous_web"]
            and digest(prev / "devdesk-host") == plan["previous"],
            "Baseline drift",
        )
        require(
            tree(src / "web") == plan["web"]
            and plan["source"] == plan["binary"]["source"],
            "Candidate drift",
        )
        subprocess.run(
            [
                "node",
                "--input-type=module",
                "-e",
                "const [m,file,pub,id]=process.argv.slice(1); (await import(m)).check(file,JSON.parse(id),pub)",
                ATTEST.as_uri(),
                src / "devdesk-host",
                self.r["publisher_key"],
                json.dumps(plan["binary"]),
            ],
            check=True,
        )
        for path in [prev, src]:
            subprocess.run(
                ["/usr/bin/codesign", "--verify", "--strict", path / "devdesk-host"],
                check=True,
            )

    def stop(self, api, instance, pid):
        require(
            api.capabilities()["lifecycle"]["instance_id"] == instance
            and process(self.port) == pid,
            "Host changed before drain",
        )
        no_active_work(self.data, self.r.get("recovery"))
        require(
            not api.request("/drain")["running"],
            "In-flight turns; wait before switching",
        )
        api.request("/drain", {"instance_id": instance})
        for _ in range(240):
            try:
                os.kill(pid, 0)
            except ProcessLookupError:
                require(process(self.port) is None, "Port was taken")
                return
            time.sleep(0.5)
        api.request("/drain", {"instance_id": instance, "cancel": True})
        raise RuntimeError("Drain timeout")

    def start(self, path):
        require(process(self.port) is None, "Another Host owns this port")
        with (self.runtime / "launcher.lock").open("ab") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        env = {
            k: v
            for k, v in os.environ.items()
            if k
            in (
                "HOME",
                "USER",
                "LOGNAME",
                "SHELL",
                "PATH",
                "TMPDIR",
                "LANG",
                "LC_ALL",
                "SSH_AUTH_SOCK",
                "DOCKER_HOST",
                "DOCKER_CONTEXT",
            )
        }
        env["DEVDESK_ASSISTANT_DELIVERY"] = str(self.queue)
        env["DEVDESK_ENV_FILE"] = self.r["environment"]
        trial = Path(self.r["cwd"]) / "web"
        if (trial / "node_modules/playwright/package.json").is_file():
            browser = subprocess.check_output(
                [
                    "node",
                    "-p",
                    "require('./node_modules/playwright').chromium.executablePath()",
                ],
                cwd=trial,
                env=env,
                timeout=5,
                text=True,
            ).strip()
            if Path(browser).is_file():
                env.update(
                    DEVDESK_TRIAL_WEB_ROOT=str(trial), DEVDESK_TRIAL_BROWSER_BIN=browser
                )
        cmd = [
            sys.executable,
            self.r["launcher"],
            path / "devdesk-host",
            "--data",
            self.data,
            "--port",
            str(self.port),
            "--prepare-credentials",
            "--builtin-packages",
            self.packages,
            "--enable-builtin-packages",
            "--web-dir",
            path / "web",
        ]
        with (path / "launcher.log").open("ab") as log:
            child = subprocess.Popen(
                cmd,
                cwd=self.r["cwd"],
                stdin=subprocess.DEVNULL,
                stdout=log,
                stderr=log,
                env=env,
                start_new_session=True,
            )
        for _ in range(300):
            if child.poll() is not None:
                raise RuntimeError("Host failed to start, inspect private launcher log")
            try:
                api = Api(self.port)
                api.capabilities()
                return api
            except (OSError, ValueError):
                time.sleep(0.5)
        if child.poll() is None and process(self.port) is None:
            # Terminate only our own non-serving process via the trusted launcher.
            child.terminate()
            child.wait(timeout=30)
        raise RuntimeError("Health check timeout")

    def probe(self, plan, restore=False, *, historical=False):
        path = self.root / plan["id"] / ("previous" if restore else "candidate")
        binary = plan["previous"] if restore else plan["binary"]["sha256"]
        pid = serving(self.runtime, self.port, self.data, binary)
        api = Api(self.port)
        caps = api.capabilities()
        instance = caps["lifecycle"]["instance_id"]
        require(
            instance != plan["instance"] and pid != plan["pid"],
            "Old writer is still serving",
        )
        require(
            fingerprint(work(api, self.g)) == fingerprint(plan["projects"]),
            "Project or package mismatch",
        )
        with api.http.open(api.origin + "/", timeout=15) as page:
            require(
                sha(page.read()) == digest(path / "web/index.html"), "Wrong Web bundle"
            )
        if not restore:
            require(
                "capability.execute" in caps["discovery"]["handlers"],
                "Missing assistant",
            )
            if plan["id"] != "bootstrap":
                # Re-reading a completed receipt is not new release authority.
                # Verify it against local ledgers even when GitHub is offline.
                if historical:
                    req, summary = self.check_request(api, plan["id"])
                    revision = verify_delivery(self.g, req, summary)
                else:
                    revision = self.pin(plan["id"], api)
                    req = read(self.queue / (plan["id"] + ".request"))
                require(revision == plan["source"], "Delivery changed")
                require(req == plan["request"], "Wrong request")
                # The independent, operator-selected original case must still pass.
                check_case(caps, self.r["acceptance"])
        return {
            "successor": instance,
            "pid": pid,
            "binary": binary,
            "web": str(path / "web"),
            "web_digest": tree(path / "web"),
        }

    def record(self, plan, status, **fields):
        req = plan["request"]
        result = dict(
            id=plan["id"],
            execution=req["execution"] if req else None,
            status=status,
            instance=plan["instance"],
            candidate_source=plan["source"],
            updated=int(time.time() * 1000),
            **fields,
        )
        folder = self.root / plan["id"]
        exclusive(folder / (str(time.time_ns()) + "-" + status + ".json"), result)
        atomic(folder / "state.json", result)
        if req:
            public = {k: v for k, v in result.items() if k not in ("web", "pid")}
            atomic(self.queue / (plan["id"] + ".status"), public)
        return result

    def check_credentials(self, folder, plan):
        # Only the operator's frozen references. A candidate may require a new
        # macOS Keychain decision. Do that before taking the active service down.
        refs = self.r.get("credential_checks", ["github"])
        for ref in refs:
            require(
                isinstance(ref, str) and ref and not ref.startswith("-"),
                "Invalid credential reference",
            )
            result = subprocess.run(
                [
                    folder / "candidate/devdesk-host",
                    "--data",
                    self.data,
                    "--authorize-credential",
                    ref,
                ],
                cwd=folder,
                env={
                    k: os.environ[k]
                    for k in ("HOME", "PATH", "USER", "TMPDIR")
                    if k in os.environ
                },
                capture_output=True,
                timeout=120,
                check=True,
            )
            require(
                result.stdout.strip() == b"credential_authorized",
                "Keychain approval not confirmed",
            )
        self.check_files(folder, plan)

    def apply(self, operation, approval):
        folder = self.root / operation
        plan = read(folder / "plan.json")
        require(fingerprint(plan) == approval, "Approval must bind the complete plan")
        if (folder / "intent").exists():
            return self.inspect(operation)
        self.check_files(folder, plan)
        self.check_credentials(folder, plan)
        api = Api(self.port)
        require(
            plan["deadline"] > time.time() * 1000
            and self.pin(operation, api) == plan["source"] == remote_head(self.g),
            "Stale approval",
        )
        require(
            serving(self.runtime, self.port, self.data, plan["previous"])
            == plan["pid"],
            "Wrong live baseline",
        )
        require(
            fingerprint(work(api, self.g)) == fingerprint(plan["projects"]),
            "Project changed",
        )
        if plan["request"]:
            require(
                read(self.queue / (operation + ".request")) == plan["request"],
                "Request drift",
            )
        no_active_work(self.data, self.r.get("recovery"))
        drain = api.request("/drain")
        require(
            not drain["running"]
            and not drain["draining"]
            and not drain.get("active_writers", 0),
            "Wait for running work",
        )
        exclusive(folder / "intent", {"approval": approval})
        self.record(plan, "draining")
        try:
            self.stop(api, plan["instance"], plan["pid"])
            self.record(plan, "stopped")
            no_active_work(self.data, self.r.get("recovery"))
            # Preserve the data directory. Never overwrite post-cutover writes.
            subprocess.run(["/bin/cp", "-cR", self.data, folder / "backup"], check=True)
            require(
                digest(folder / "backup/core/.devdesk-dataset")
                == digest(self.data / "core/.devdesk-dataset"),
                "Backup failed",
            )
            self.check_files(folder, plan)
            self.record(plan, "starting")
            self.start(folder / "candidate")
            result = self.probe(plan)
        except Exception as error:
            self.record(plan, "needs_reconciliation", reason=type(error).__name__)
            if process(self.port) == plan["pid"]:
                raise
            return self.restore(operation, approval)
        atomic(self.root / "current.json", result)
        return self.record(plan, "verified", **result)

    def inspect(self, operation):
        folder = self.root / operation
        plan = read(folder / "plan.json")
        state = (
            read(folder / "state.json")
            if (folder / "state.json").exists()
            else {
                "status": "needs_reconciliation"
                if (folder / "intent").exists()
                else "prepared"
            }
        )
        if state["status"] in ("verified", "rolled_back"):
            require(
                plan["id"] == operation
                and read(folder / "intent")["approval"] == fingerprint(plan),
                "Unbound handoff receipt",
            )
            observed = self.probe(
                plan, state["status"] == "rolled_back", historical=True
            )
            require(
                all(
                    state[k] == observed[k]
                    for k in ("successor", "binary", "web_digest", "pid")
                ),
                "Instance changed after handoff",
            )
        return state

    def reconcile(self, operation, approval):
        """Adopt a confirmed successor after an interrupted handoff. Never start one here."""
        folder = self.root / operation
        plan = read(folder / "plan.json")
        require(
            fingerprint(plan) == approval == read(folder / "intent")["approval"],
            "Approval mismatch",
        )
        self.check_files(folder, plan)
        current = self.inspect(operation)
        if current["status"] in ("verified", "rolled_back"):
            return current
        actual = digest(self.runtime / "devdesk-host")
        require(
            actual in (plan["previous"], plan["binary"]["sha256"]), "Unknown process"
        )
        restore = actual == plan["previous"]
        result = self.probe(plan, restore)
        atomic(self.root / "current.json", result)
        return self.record(plan, "rolled_back" if restore else "verified", **result)

    def restore(self, operation, approval):
        folder = self.root / operation
        plan = read(folder / "plan.json")
        require(
            fingerprint(plan) == approval
            and read(folder / "intent")["approval"] == approval,
            "Missing restore authorization",
        )
        recorded = (
            read(folder / "state.json") if (folder / "state.json").exists() else {}
        )
        if recorded.get("status") == "rolled_back":
            return self.inspect(operation)
        require(
            plan["id"] == operation and plan["recipe"] == fingerprint(self.r),
            "Recipe mismatch",
        )
        if recorded.get("status") == "verified":
            # Restoring a degraded release must not require the failing business
            # probe (or the remote forge) to be healthy. Bind the exact successor.
            require(
                recorded["binary"] == plan["binary"]["sha256"]
                and recorded["pid"]
                == serving(self.runtime, self.port, self.data, recorded["binary"])
                and recorded["successor"]
                == Api(self.port).capabilities()["lifecycle"]["instance_id"],
                "Refuse to roll back a different instance",
            )
        previous = folder / "previous"
        require(
            digest(previous / "devdesk-host") == plan["previous"]
            and tree(previous / "web") == plan["previous_web"],
            "Restore baseline changed",
        )
        try:
            self.record(plan, "restoring")
            if process(self.port):
                pid = serving(
                    self.runtime, self.port, self.data, plan["binary"]["sha256"]
                )
                api = Api(self.port)
                instance = api.capabilities()["lifecycle"]["instance_id"]
                if recorded.get("status") == "verified":
                    require(
                        instance == recorded["successor"] and pid == recorded["pid"],
                        "Successor changed",
                    )
                self.stop(api, instance, pid)
            self.start(previous)
            result = self.probe(plan, True)
        except Exception as error:
            self.record(plan, "needs_reconciliation", reason=type(error).__name__)
            raise
        atomic(self.root / "current.json", result)
        return self.record(plan, "rolled_back", **result)


def check_case(caps, case):
    value = caps
    for key in case["path"]:
        value = value[key]
    require(
        type(value) is type(case["expected"]) and value == case["expected"],
        "Original acceptance failed",
    )


def grant(api, spec):
    require(
        isinstance(spec["operator"], str)
        and spec["operator"].strip()
        and isinstance(spec["expires"], int)
        and spec["expires"] > time.time_ns() // 1_000_000
        and spec.get("type_ref", "software-development.feature:1")
        == "software-development.feature:1",
        "Expected an operator, future expiry and software Feature type",
    )
    return {
        "project": spec["project"],
        "epoch": binding_epoch(api, spec["digest"]),
        "operator": spec["operator"],
        "expires": spec["expires"],
        "drafts": {
            "title": spec.get("title", "软件开发项目 Feature 草稿与前置依赖"),
            "type_ref": "software-development.feature:1",
            "digest": spec["digest"],
        },
    }


def enroll_drafts(root, spec, api=None):
    """Grant Feature registration only, without workflow or publisher access."""
    private(root)
    private(root / "queue")
    require(not (root / "recipe.json").exists(), "Use a new authority directory")
    api = api or Api(spec["port"])
    g = {**grant(api, spec), "drafts_only": True}
    bound_projects(api, g)
    exclusive(root / "queue/authority.json", g)
    return {"authority": fingerprint(g), "project": g["project"]}


def enroll(root, spec, key):
    """Freeze local, already approved deployment inputs from the live project."""
    api = Api(spec["port"])
    data = Path(spec["data"]).resolve(strict=True)
    cwd = Path(spec["cwd"]).resolve(strict=True)
    require(
        not (root / "recipe.json").exists()
        and not (root / "queue/authority.json").exists()
        and not key.resolve().is_relative_to(root)
        and not key.is_symlink(),
        "Use a new recipe and separate publisher",
    )
    base = grant(api, spec)
    epoch = base["epoch"]
    scope = {"project_id": spec["project"], "domain_epoch": epoch}
    current = api.rpc("query.workspace", limit=1, **scope)["active_project"][
        "workspace_definition"
    ]
    require(
        current["repository"] == spec["repository"]
        and current["mainline"] == spec["branch"],
        "Unexpected project destination",
    )
    cfg = api.rpc("query.project_configuration", **scope)["configuration"]
    require(
        cfg["id"] == spec["configuration"],
        "Save the approved project configuration first",
    )
    g = {
        **base,
        "configuration": cfg["id"],
        "standard": cfg["data"]["standard_ref"],
        "workflow": cfg["data"]["workflow_ref"],
        "settings_digest": fingerprint(cfg["data"]),
        "destination": current,
        "target": {"port": spec["port"], "dataset": dataset(data)},
    }
    work(api, g)
    require(remote_head(g) == spec["bootstrap"], "Unexpected bootstrap commit")
    runtime = (
        Path.home()
        / "Library/Application Support/DevDesk/runtime"
        / sha(os.fsencode(f"data:{data}"))
    )
    web = Path(spec["web"]).resolve(strict=True)
    previous = {
        "web": str(web),
        "web_digest": tree(web),
        "binary": digest(runtime / "devdesk-host"),
    }
    serving(runtime, spec["port"], data, previous["binary"])
    with api.http.open(api.origin + "/", timeout=12) as page:
        require(
            sha(page.read()) == digest(web / "index.html"), "Unexpected baseline Web"
        )
    pub = subprocess.check_output(
        [
            "node",
            "-e",
            """const fs=require('node:fs'), c=require('node:crypto'), k=process.argv[1];
if(!fs.existsSync(k)) fs.writeFileSync(k,c.generateKeyPairSync('ed25519').privateKey.export({type:'pkcs8',format:'pem'}),{mode:0o600,flag:'wx'});
const p=c.createPrivateKey(fs.readFileSync(k)); if(p.asymmetricKeyType!=='ed25519'||(fs.statSync(k).mode & 0o077)) process.exit(1);
console.log(c.createPublicKey(p).export({type:'spki',format:'der'}).subarray(-32).toString('base64'))""",
            key,
        ],
        text=True,
    ).strip()
    private(root / "queue")
    packages = root / "packages"
    tree(Path(spec["packages"]))
    shutil.copytree(spec["packages"], packages)
    launcher = root / "run-host.py"
    shutil.copy2(spec["launcher"], launcher)
    recipe = {
        "port": spec["port"],
        "data": str(data),
        "dataset": dataset(data),
        "authority": fingerprint(g),
        "bootstrap": spec["bootstrap"],
        "launcher": str(launcher),
        "launcher_digest": digest(launcher),
        "packages": str(packages),
        "packages_digest": tree(packages),
        "environment": str(cwd / ".env"),
        "cwd": str(cwd),
        "publisher_key": pub,
        "previous": previous,
        "acceptance": spec["acceptance"],
        "credential_checks": spec.get("credential_checks", ["github"]),
        "recovery": spec.get("recovery"),
    }
    exclusive(root / "recipe.json", recipe)
    exclusive(root / "queue/authority.json", g)
    return {"authority": fingerprint(g), "project": g["project"], "target": g["target"]}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "action",
        choices=[
            "enroll",
            "enroll-drafts",
            "build",
            "stage",
            "apply",
            "inspect",
            "restore",
            "reconcile",
            "observe",
        ],
    )
    parser.add_argument("root", type=Path)
    parser.add_argument("operation")
    parser.add_argument("--checkout", type=Path)
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--publisher", type=Path)
    parser.add_argument("--source")
    parser.add_argument("--approval")
    parser.add_argument("--spec", type=Path)
    args = parser.parse_args()
    require(
        args.operation == "bootstrap" or re.fullmatch("[0-9a-f]{64}", args.operation),
        "Invalid release id",
    )
    os.umask(0o077)
    private(args.root)
    with (args.root / "lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if args.action == "enroll-drafts":
            print(json.dumps(enroll_drafts(args.root, read(args.spec))))
            return
        if args.action == "enroll":
            print(json.dumps(enroll(args.root, read(args.spec), args.publisher)))
            return
        runner = Supervisor(args.root)
        if args.action == "build":
            result = runner.build(args.operation, args.source, args.publisher)
        elif args.action == "stage":
            result = runner.stage(
                args.operation, args.checkout, args.binary, args.publisher
            )
        elif args.action == "inspect":
            result = runner.inspect(args.operation)
        elif args.action == "observe":
            req, summary = runner.check_request(Api(runner.port), args.operation)
            result = {
                "execution": req["execution"],
                "status": summary["record"]["data"]["status"],
                "delivery": summary.get("delivery"),
            }
        elif args.action == "reconcile":
            result = runner.reconcile(args.operation, args.approval)
        elif args.action == "apply":
            result = runner.apply(args.operation, args.approval)
        else:
            result = runner.restore(args.operation, args.approval)
        print(json.dumps(result, ensure_ascii=False))


if __name__ == "__main__":
    main()
