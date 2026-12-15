"""An isolated loopback website. No Host credentials or package code in the browser."""

from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from http.cookies import SimpleCookie
from urllib import request, parse, error
import hashlib
import json
import secrets
import uuid

OPERATIONS = {
    "list",
    "describe",
    "upload.begin",
    "upload.commit",
    "upload.cancel",
    "submit",
    "get",
    "list_requests",
    "respond",
    "cancel",
    "files",
    "acknowledge",
    "query",
    "command",
}


class External:
    def __init__(self, origin, context, token):
        self.origin = origin
        self.context = context
        self.token = token

    def fetch(self, path, data=None, headers=None):
        return request.urlopen(
            request.Request(
                self.origin + path,
                data=data,
                headers={"Authorization": "Bearer " + self.token, **(headers or {})},
            ),
            timeout=90,
        )

    def rpc(self, operation, **params):
        assert operation in OPERATIONS
        body = {
            "jsonrpc": "2.0",
            "method": "service." + operation,
            "id": str(uuid.uuid4()),
            "params": {**params, **self.context},
        }
        with self.fetch(
            "/rpc", json.dumps(body).encode(), {"Content-Type": "application/json"}
        ) as response:
            result = json.load(response)
        if "error" in result:
            raise ValueError(result["error"])
        return result["result"]

    def upload(self, name, content, key):
        sha = lambda data: hashlib.sha256(data).hexdigest()
        upload = self.rpc(
            "upload.begin",
            name=name,
            size=len(content),
            command_id=key,
            sha256=sha(content),
            purpose="input",
        )
        uid = upload["upload_id"]
        offset = upload["offset"]
        while offset < len(content):
            part = content[offset : offset + upload["chunk_size"]]
            q = parse.urlencode(
                {
                    **self.context,
                    "upload_id": uid,
                    "offset": offset,
                    "sha256": sha(part),
                }
            )
            with self.fetch(
                "/service/chunk?" + q,
                part,
                {"Content-Type": "application/octet-stream"},
            ) as response:
                receipt = json.load(response)
                assert receipt["offset"] == offset + len(part)
                offset = receipt["offset"]
        return self.rpc("upload.commit", upload_id=uid, command_id=key)

    def stream(self, kind, **params):
        assert kind in ("file", "events")
        return self.fetch(
            "/service/" + kind + "?" + parse.urlencode({**params, **self.context})
        )


class Website(ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self, users):
        super().__init__(("127.0.0.1", 0), Handler)
        self.users = {secrets.token_hex(32): clients for clients in users.values()}
        self.logins = dict(zip(users, self.users))
        self.url = "http://127.0.0.1:" + str(self.server_port)


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def begin(self, mime, status=200, **headers):
        self.send_response(status)
        self.send_header("Content-Type", mime)
        self.send_header("Cache-Control", "no-store")
        self.send_header(
            "Content-Security-Policy",
            "default-src 'self'; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'",
        )
        self.send_header("X-Content-Type-Options", "nosniff")
        for name, value in headers.items():
            self.send_header(name, value)
        self.end_headers()

    def reply(self, value, status=200):
        self.begin("application/json", status)
        self.wfile.write(json.dumps(value).encode())

    def handle_site(self):
        if (
            self.headers.get("Host") != self.server.url[7:]
            or self.headers.get("Origin", self.server.url) != self.server.url
        ):
            return self.send_error(403)
        jar = SimpleCookie(self.headers.get("Cookie", ""))
        clients = self.server.users.get(jar["demo"].value) if "demo" in jar else None
        if not clients:
            return self.send_error(403)
        url = parse.urlsplit(self.path)
        params = dict(parse.parse_qsl(url.query))
        if url.path in ("/", "/app.js"):
            self.begin(
                "text/html; charset=utf-8"
                if url.path == "/"
                else "text/javascript; charset=utf-8"
            )
            return self.wfile.write(
                Path(__file__)
                .with_name("index.html" if url.path == "/" else "app.js")
                .read_bytes()
            )
        if url.path == "/services":
            return self.reply(list(clients))
        client = clients[params.pop("service")]
        if self.command == "POST":
            size = int(self.headers["Content-Length"])
            if not 0 <= size <= 64 * 1024 * 1024:
                return self.send_error(413)
            body = self.rfile.read(size)
            if url.path == "/upload":
                return self.reply(client.upload(params["name"], body, params["key"]))
            op = url.path.removeprefix("/api/")
            if not url.path.startswith("/api/") or op not in OPERATIONS:
                return self.send_error(404)
            return self.reply(client.rpc(op, **json.loads(body)))
        if url.path == "/events":
            with client.stream(
                "events",
                request_id=params["request_id"],
                cursor=self.headers.get("Last-Event-ID", params.get("cursor", "0")),
            ) as upstream:
                self.begin("text/event-stream")
                for line in upstream:
                    self.wfile.write(line)
                    self.wfile.flush()
            return
        if url.path == "/file":
            with client.stream(
                "file",
                request_id=params["request_id"],
                file_id=params["file_id"],
                revision=int(params["revision"]),
            ) as upstream:
                body = upstream.read()
                digest = hashlib.sha256(body).hexdigest()
                if upstream.headers["ETag"] != '"' + digest + '"':
                    return self.send_error(502)
                self.begin(
                    "application/octet-stream",
                    **{"Content-Disposition": "attachment", "ETag": '"' + digest + '"'},
                )
                return self.wfile.write(body)
        self.send_error(404)

    def do_GET(self):
        try:
            self.handle_site()
        except (BrokenPipeError, ConnectionResetError):
            pass
        except (ValueError, KeyError, error.HTTPError, error.URLError) as exc:
            self.reply({"error": str(exc)}, 403)

    do_POST = do_GET
