"""Two fresh Control test processes, one durable outbox, one loopback receiver."""

import hashlib
import hmac
import json
import os
import secrets
import subprocess
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

from domain_runtime import ROOT, infrastructure
from runtime_pool import Pool


def test_host():
    run = subprocess.run(
        [
            "cargo",
            "test",
            "--locked",
            "-p",
            "devdesk-host",
            "--no-run",
            "--message-format=json-render-diagnostics",
        ],
        cwd=ROOT,
        text=True,
        stdout=subprocess.PIPE,
        check=True,
    )
    for line in run.stdout.splitlines():
        item = json.loads(line)
        if (
            item.get("executable")
            and item["profile"]["test"]
            and item["target"]["name"] == "devdesk-host"
        ):
            return item["executable"]
    raise AssertionError("missing host test executable")


def exercise(args):
    exe = test_host()
    received = []
    secret = secrets.token_hex(24)

    class Handler(BaseHTTPRequestHandler):
        def do_POST(self):
            raw = self.rfile.read(int(self.headers["Content-Length"]))
            ts = self.headers["X-DevDesk-Timestamp"].encode()
            digest = hmac.new(secret.encode(), ts + b"." + raw, "sha256").hexdigest()
            assert self.headers["X-DevDesk-Signature"] == "v1=" + digest
            assert b"private" not in raw and self.path == "/outbox"
            assert json.loads(raw)["id"] == self.headers["X-DevDesk-Delivery"]
            received.append(raw)
            # Receiver committed, but returned a temporary error.
            self.send_response(503 if len(received) == 1 else 204)
            self.end_headers()

    with (
        tempfile.TemporaryDirectory() as tmp,
        HTTPServer(("127.0.0.1", 0), Handler) as server,
    ):
        root = Path(tmp)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            with infrastructure(root) as (_, cfg), Pool(root, cfg, args) as pool:
                target = f"http://receiver.example.test:{server.server_port}/outbox"
                for first in (True, False):
                    pool.path.write_text(
                        json.dumps(
                            dict(
                                pool.cfg,
                                bootstrap=first,
                                transaction_only=True,
                                webhook={"url": target, "secret": secret},
                            )
                        )
                    )
                    subprocess.run(
                        [
                            exe,
                            "--exact",
                            "cluster::webhook::local_delivery_replica",
                            "--ignored",
                        ],
                        cwd=root,
                        env={**os.environ, "DEVDESK_CLUSTER_CONFIG": str(pool.path)},
                        check=True,
                        timeout=30,
                    )
        finally:
            server.shutdown()
    # Tried again after an error, and sent again by an administrator.
    assert len(received) == 3 and len(set(received)) == 1
    result = {
        "posts": len(received),
        "unique": len(set(received)),
        "signed": True,
        "delivery": json.loads(received[0])["id"],
        "sha256": hashlib.sha256(received[0]).hexdigest(),
    }
    (args.out / "webhook.json").write_text(json.dumps(result))
    print(result)
