"""A deployment whose handler and material processor do what a request title says.

Shared by the failure and continuity suites. Disposable PostgreSQL and object store only.
"""

import argparse
import base64
import contextlib
import hashlib
import json
import os
import runpy
import socket
import socketserver
import subprocess
import tempfile
import threading
import uuid
from pathlib import Path

from domain_runtime import ROOT, infrastructure, port, until
from runtime_pictures import picture
from runtime_pool import Pool

HANDLER = """
handlers["intake-register.register"] = ({ input, state, receipt, files, ...context }) => {
  const [verb, value] = input.title.split(" ");
  const done = (extra) => ({ state: { stage: "done" }, effect: { kind: "complete", files: [],
    result: { title: input.title.slice(0, 64), confirmed: false, ...extra } } });
  const burn = (until) => { while (Date.now() < until); };
  switch (verb) {
    case "steps": {
      const n = state?.n ?? 0;
      return n < Number(value) ? { state: { n: n + 1 }, effect: { kind: "continue" } } : done();
    }
    case "slow": burn(Date.now() + Number(value)); return done();
    // Takes a place and no processor, like a step that waits for something outside.
    case "wait": Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, Number(value)); return done();
    case "until": burn(Number(value)); return done();
    case "refuse": throw Object.assign(new Error("到货日期无效"), { code: "invalid_arrival" });
    case "crash": throw new Error("secret detail of the handler");
    case "illegal": return { state: {}, effect: { kind: "teleport" } };
    case "fail": return { state: {}, effect: { kind: "fail", message: "供应商已停用" } };
    case "read":
      return state ? done({ text: receipt.materials[0].regions[0].text })
        : { state: { stage: "read" }, effect: { kind: "material", operation: "recognize",
            materials: files.map((f) => f.file_id) } };
    default: return done();
  }
};
"""

# Stands for the managed processor. It counts its recognitions and waits as long as `delay` says.
# Every other operation is done by the processor itself.
PROCESSOR = f"""
import pathlib, subprocess, sys
MANAGED = pathlib.Path({str(ROOT / "sdk/domain/lib/materials")!r})
""" + """
import json, time
request = json.load(sys.stdin)
if request["operation"] != "recognize":
    managed = [sys.executable, str(MANAGED / pathlib.Path(__file__).name), *sys.argv[1:]]
    sys.exit(subprocess.run(managed, input=json.dumps(request).encode()).returncode)
with open("calls", "a") as calls:
    calls.write("x")
delay = pathlib.Path("delay")
time.sleep(float(delay.read_text()) if delay.exists() else 0)
pages = [{"sha256": m["sha256"], "engine": "ocr.local/1", "regions": [{"key": "all", "text": "读数 42"}]}
         for m in request["materials"]]
print(json.dumps({"ok": True, "result": {"materials": pages, "usage": {"reserved_micros": 0}}}))
"""


def customize(package, manifest):
    service = manifest["services"][0]
    service["input_schema"]["properties"]["title"].pop("maxLength")
    service.update(
        min_files=0,
        max_files=8,
        materials=["recognize"],
        ocr=["ocr.local/1"],
    )
    with (package / "runtime/worker.mjs").open("a") as worker:
        worker.write(HANDLER)


def exclusive(text):
    """An edit of records that no transaction of the service can overwrite."""
    return f"BEGIN; SELECT 1 FROM runtime_authority FOR UPDATE; {text}; COMMIT"


class Scene(Pool):
    """The pool, the database behind it, and the processor's own directory."""

    def __init__(self, root, name, cfg, args, change=customize, **settings):
        super().__init__(root, cfg, args)
        self.database = name
        package = root / "scene.zip"
        runpy.run_path(str(ROOT / "tests/fixtures/intake/build.py"))["build"](
            package, customize=change
        )
        digest = hashlib.sha256(package.read_bytes()).hexdigest()
        self.cfg.update(digest=digest, packages={digest: str(package)}, **settings)
        self.sdk = root / "processor"
        (self.sdk / "lib/materials").mkdir(parents=True)
        (self.sdk / "lib/materials/run.py").write_text(PROCESSOR)

    def sql(self, text):
        return subprocess.run(
            "docker exec -i".split()
            + [self.database]
            + "psql -X -U postgres -Atq -v ON_ERROR_STOP=1".split(),
            input=text,
            text=True,
            check=True,
            capture_output=True,
        ).stdout.strip()

    def edit(self, text):
        self.sql(exclusive(text))

    def row(self, rid):
        return json.loads(
            self.sql(
                f"SELECT body FROM runtime_record WHERE kind='request' AND key='{rid}'"
            )
        )

    def timeline(self, rid):
        return self.rpc("events", "admin", request_id=rid)

    def submit(self, title, **params):
        return self.rpc(
            "submit", input={"title": title}, request_key=uuid.uuid4().hex, **params
        )["request_id"]

    def upload(self):
        return self.rpc(
            "upload",
            name="meter.png",
            media_type="image/png",
            content_base64=base64.b64encode(picture(os.urandom(64))).decode(),
        )["file_id"]

    def calls(self):
        """How often the material processor was started."""
        path = self.sdk / "calls"
        return len(path.read_text()) if path.exists() else 0

    def settled(self, rid, seconds=60):
        """The request once it is finished or stopped, whatever the outcome."""

        def poll():
            r = self.rpc("get", request_id=rid)
            return r["status"] in ("completed", "failed", "cancelled", "blocked") and r

        return until(poll, seconds)


class DockerDoor:
    """A Docker endpoint for one Runtime that a test can take away and give back."""

    def __init__(self):
        named = "docker context inspect --format {{.Endpoints.docker.Host}}".split()
        host = os.environ.get("DOCKER_HOST") or subprocess.check_output(
            named, text=True
        )
        self.path = host.strip().removeprefix("unix://")
        self.port = port()
        self.server = None
        self.pairs = []

    def open(self):
        door = self

        class Pass(socketserver.BaseRequestHandler):
            def handle(self):
                with socket.socket(socket.AF_UNIX) as daemon:
                    daemon.connect(door.path)
                    door.pairs.append((self.request, daemon))
                    back = threading.Thread(target=copy, args=(daemon, self.request))
                    back.start()
                    copy(self.request, daemon)
                    back.join()

        class Server(socketserver.ThreadingTCPServer):
            daemon_threads = True
            allow_reuse_address = True

        self.server = Server(("127.0.0.1", self.port), Pass)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self):
        self.server.shutdown()
        self.server.server_close()
        for pair in self.pairs:
            for end in pair:
                with contextlib.suppress(OSError):
                    end.shutdown(socket.SHUT_RDWR)
        self.pairs.clear()

    @contextlib.contextmanager
    def used(self):
        """Processes started inside reach Docker through this door only."""
        before = os.environ.get("DOCKER_HOST")
        os.environ["DOCKER_HOST"] = f"tcp://127.0.0.1:{self.port}"
        try:
            yield
        finally:
            del os.environ["DOCKER_HOST"]
            if before:
                os.environ["DOCKER_HOST"] = before


def copy(source, target):
    with contextlib.suppress(OSError):
        while data := source.recv(65536):
            target.sendall(data)
    with contextlib.suppress(OSError):
        target.shutdown(socket.SHUT_WR)


@contextlib.contextmanager
def scene(args, **settings):
    args.topology = "machines"
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="devdesk-scene-") as tmp:
        root = Path(tmp)
        with (
            infrastructure(root) as (name, cfg),
            Scene(root, name, cfg, args, **settings) as pool,
        ):
            yield pool


def main(description, cases):
    """`script [case...] --host H --out D`; without names every case runs."""
    parser = argparse.ArgumentParser(description=description)
    parser.add_argument("cases", nargs="*", choices=[[], *cases], default=[])
    parser.add_argument("--host", type=Path, default=ROOT / "target/debug/devdesk-host")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    for name in args.cases or cases:
        cases[name](args)
        print(f"{name}: OK", flush=True)
