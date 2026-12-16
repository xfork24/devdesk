"""Isolated HTTP and browser checks for the mock website. No Host is used."""

import argparse
import hashlib
import json
import secrets
import subprocess
import sys
import threading
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

sys.path.insert(
    0, str(Path(__file__).resolve().parents[1] / "fixtures/domain-services/site")
)
from server import External, Journal, Website

FILE = b"UNIQUE-BINARY-CONTENT"
DIGEST = hashlib.sha256(FILE).hexdigest()


class Service(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send(self, body, kind="application/json", status=200):
        self.send_response(status)
        self.send_header("Content-Type", kind)
        if kind == "application/octet-stream":
            self.send_header("ETag", '"' + DIGEST + '"')
        self.end_headers()
        self.wfile.write(body if isinstance(body, bytes) else json.dumps(body).encode())

    def do_POST(self):
        data = self.rfile.read(int(self.headers["Content-Length"]))
        if self.path.startswith("/service/chunk"):
            params = parse_qs(urlsplit(self.path).query)
            assert params["sha256"][0] == hashlib.sha256(data).hexdigest()
            return self.send({"offset": int(params["offset"][0]) + len(data)})
        envelope = json.loads(data)
        params = envelope["params"]
        service = params["service"]
        op = envelope["method"].removeprefix("service.")
        reply = {"id": envelope["id"], "jsonrpc": "2.0"}
        if op == "describe":
            result = {
                "title": "Task " + service,
                "modes": ["none"],
                "max_files": 1,
                "input_schema": {
                    "required": ["title"],
                    "properties": {"title": {"type": "string"}},
                },
            }
        elif op == "list_requests":
            result = {
                "items": [
                    {
                        "service": service,
                        "request_id": service + "-request",
                        "status": "completed",
                    }
                ]
            }
        elif op == "submit":
            result = {"request_id": service + "-request"}
        elif op == "get":
            result = {
                "request_id": params["request_id"],
                "revision": 1,
                "status": "completed",
                "result": {"title": "Receipt " + service},
                "files": [
                    {
                        "kind": "final",
                        "file_id": "receipt",
                        "revision": 1,
                        "sha256": DIGEST,
                        "name": "receipt.bin",
                    }
                ],
            }
        elif op == "upload.begin":
            result = {"upload_id": "upload", "chunk_size": 8, "offset": 0}
        elif op == "upload.commit":
            result = {"file_id": "input", "sha256": DIGEST}
        else:
            private = {
                "workflow_id": "private-identifier",
                "authorization": self.headers["Authorization"],
                "bytes": "private-payload",
                "error_path": "/tmp/private-data",
            }
            problem = {
                "code": -32000,
                "message": "Rejected " + self.headers["Authorization"],
                "data": {"code": "blocked", **private},
            }
            return self.send(
                {**reply, "error": problem}, status=400 if op == "cancel" else 200
            )
        self.send({**reply, "result": result})

    def do_GET(self):
        if self.path.startswith("/service/file"):
            return self.send(FILE, "application/octet-stream")
        assert self.path.startswith("/service/events")
        frames = []
        for n in range(1, 166):
            event = (
                "request.completed"
                if n == 165
                else "extra.stage"
                if n == 164
                else "progress"
            )
            item = {
                "type": event,
                "seq": n,
                "request_id": "alpha-request",
                "status": "completed" if n == 165 else "running",
                "detail": {"stage": str(n), "execution_id": "private-identifier"},
            }
            frames.append(f"id: {n}\nevent: {event}\ndata: {json.dumps(item)}\n\n")
        self.send("".join(frames).encode(), "text/event-stream")


@contextmanager
def running(server):
    with server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server
        finally:
            server.shutdown()
            thread.join(5)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, help="Optional browser screenshots")
    args = parser.parse_args()
    if args.out:
        args.out.mkdir(parents=True, exist_ok=True)
    with running(ThreadingHTTPServer(("127.0.0.1", 0), Service)) as upstream:
        origin = f"http://127.0.0.1:{upstream.server_port}"
        captured = []

        def client(service):
            return External(
                origin,
                {"project_id": "private-project", "service": service, "version": 1},
                secrets.token_hex(20),
            )

        alpha = client("alpha")
        alpha.on_rpc = lambda body, reply: captured.append((body, reply))
        detached = Journal(alpha, secrets.token_hex(20))
        for n in range(detached.MAX_ITEMS + 5):
            detached.add(
                "rpc",
                "service.get",
                {"id": str(n)},
                {"result": {"status": "completed"}},
            )
        assert detached.page({})["dropped"] == 5 and detached.detail(1) is None
        assert len(detached.page({})["items"]) == detached.PAGE_SIZE
        users = {
            "alice": {"alpha": alpha, "beta": client("beta")},
            "bob": {"alpha": client("alpha")},
        }
        with running(Website(users)) as site:
            config = {
                "url": site.url,
                "logins": site.logins,
                "out": str(args.out.resolve()) if args.out else None,
            }
            subprocess.run(
                ["node", Path(__file__).with_suffix(".mjs")],
                input=json.dumps(config),
                text=True,
                check=True,
                timeout=80,
            )
            trace = site.journals[site.logins["alice"], "alpha"]
            details = [json.loads(raw) for _, raw in trace.records.values()]
            assert len(captured) == sum("jsonrpc" in e["request"] for e in details)
            assert all(
                q["id"] == r["id"] and q["params"]["project_id"] == "private-project"
                for q, r in captured
            )
            assert sum("error" in result for _, result in captured) == 2
            assert all(
                key not in json.dumps(details)
                for key in [
                    alpha.token,
                    origin,
                    *site.logins.values(),
                    FILE.decode(),
                    "private-identifier",
                    "private-payload",
                    "private-project",
                    "private-data",
                ]
            )
            assert len([d for d in details if "event" in d["response"]]) == 165
            assert any(
                d["response"].get("sha256") == DIGEST
                and d["response"].get("size") == len(FILE)
                for d in details
            )
            assert any(d["response"].get("offset") == len(FILE) for d in details)
            print(
                "PASS",
                len(details),
                "records,",
                len(captured),
                "callback receipts, upload, download, SSE and actor isolation",
            )


if __name__ == "__main__":
    main()
