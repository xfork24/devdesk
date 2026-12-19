"""An isolated loopback website. No Host credentials or package code in the browser."""

import hashlib
import json
import re
import secrets
import threading
import time
import uuid
from collections import OrderedDict
from copy import copy
from http.cookies import SimpleCookie
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib import error, parse, request

OPERATIONS = {
    "list",
    "describe",
    "upload.begin",
    "upload.commit",
    "upload.cancel",
    "submit",
    "get",
    "list_requests",
    "interaction_link",
    "respond",
    "cancel",
    "files",
    "acknowledge",
    "query",
    "command",
}


# Keep diagnostics on the authenticated website only. The browser receives a page
# of small summaries and fetches sanitized envelopes on demand, never headers.
PRIVATE = re.compile(
    r"(?i)(?:password|token|credential|cookie|secret|api_?key|private_?key|"
    r"authorization|session_?id|grant_?id|project_?id|workflow_?id|execution_?id|"
    r"delegation_?id|agent_?id|child_?request_?id|material_?id|host_?url|"
    r"data_?root|stack(?:trace)?|traceback|content_?base64|bytes|binary|"
    r"internal|private|headers|path|repository|host_?origin|authorization_?header|"
    r"credentials|access_?key|signing_?key|base64|session_?key)$"
)
HIDDEN = "[已隐藏]"
UNSAFE = re.compile(
    r"(?i)\bbearer\s+[^\s\",;]+|\bds_[0-9a-f]{64}\b|"
    r"(?:https?://(?:127\.0\.0\.1|localhost|\[::1\])(?::\d+)?)|"
    r"(?:file://|/(?:Users|home|tmp|private|var|opt|root)/|[a-z]:\\)[^\s\"'<>]*"
)


class Journal:
    """A bounded, in-memory history for a single login and service."""

    MAX_ITEMS = 4096
    MAX_BYTES = 16 * 1024 * 1024
    PAGE_SIZE = 30

    def __init__(self, client, session):
        self.redactions = (client.token, client.origin, session)
        self.lock = threading.Lock()
        self.records = OrderedDict()
        self.total = self.size = 0

    def clean(self, value):
        if isinstance(value, dict):
            return {
                self.clean(k): HIDDEN if PRIVATE.search(k) else self.clean(v)
                for k, v in value.items()
            }
        if isinstance(value, list):
            return [self.clean(v) for v in value]
        if isinstance(value, str):
            for secret in self.redactions:
                if secret:
                    value = value.replace(secret, HIDDEN)
            return UNSAFE.sub(HIDDEN, value)
        return value

    def add(self, channel, method, request_body, response, status=200):
        data = self.clean({"request": request_body, "response": response})
        request_body, response = data["request"], data["response"]
        query = request_body.get("params", request_body)
        result = response.get("result", response.get("data", response))
        result = result if isinstance(result, dict) else {}
        failed = (
            status >= 400 or "error" in response or result.get("status") == "failed"
        )
        item = {
            "time_ms": time.time_ns() // 1_000_000,
            "channel": channel,
            "method": self.clean(method)[:128],
            "status": status,
            "failed": failed,
            "id": request_body.get("id") or response.get("id"),
            "request_id": query.get("request_id") or result.get("request_id"),
        }
        for k in ("request_id", "id"):
            item[k] = item[k][:128] if isinstance(item[k], str) else ""
        encoded = json.dumps(data, ensure_ascii=False, separators=(",", ":")).encode()
        item["size"] = len(encoded)
        if len(encoded) > self.MAX_BYTES:
            encoded = json.dumps(
                {"notice": "单条记录超过保留上限，仅显示摘要。"}
            ).encode()
        with self.lock:
            self.total += 1
            item["seq"] = self.total
            self.records[self.total] = (item, encoded)
            self.size += len(encoded)
            while len(self.records) > self.MAX_ITEMS or self.size > self.MAX_BYTES:
                _, (_, old) = self.records.popitem(last=False)
                self.size -= len(old)

    def page(self, params):
        channel = params.get("channel", "")
        term = params.get("q", "").strip().casefold()[:128]
        before = int(params.get("before", "0"))
        with self.lock:
            total = self.total
            rows = [item for item, _ in reversed(self.records.values())]
        filtered = [
            row
            for row in rows
            if (
                not channel
                or channel == row["channel"]
                or (channel == "error" and row["failed"])
            )
            and (
                not term
                or any(
                    term in row[k].casefold() for k in ("method", "request_id", "id")
                )
            )
        ]
        page = [row for row in filtered if not before or row["seq"] < before]
        return {
            "items": page[: self.PAGE_SIZE],
            "more": len(page) > self.PAGE_SIZE,
            "count": len(filtered),
            "total": total,
            "dropped": total - len(rows),
        }

    def detail(self, number):
        with self.lock:
            record = self.records.get(number)
            return record[1] if record else None


class External:
    def __init__(self, origin, context, token, on_rpc=None):
        self.origin = origin
        self.context = context
        self.token = token
        self.on_rpc = on_rpc
        self.journal = None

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
        try:
            try:
                response = self.fetch(
                    "/rpc",
                    json.dumps(body).encode(),
                    {"Content-Type": "application/json"},
                )
            except error.HTTPError as exc:
                # Some gateways preserve JSON-RPC error envelopes on non-2xx.
                if exc.headers.get_content_type() != "application/json":
                    raise
                response = exc
            with response:
                result = json.load(response)
                if not isinstance(result, dict) or (
                    response.status >= 400 and "error" not in result
                ):
                    raise ValueError("服务响应格式错误")
        except (OSError, ValueError) as exc:
            if self.journal:
                self.journal.add(
                    "rpc",
                    body["method"],
                    body,
                    {"error": "请求失败"},
                    getattr(exc, "code", 502),
                )
            raise
        if self.journal:
            self.journal.add("rpc", body["method"], body, result, response.status)
        if self.on_rpc:
            self.on_rpc(body, result)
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
            query = {
                **self.context,
                "upload_id": uid,
                "offset": offset,
                "sha256": sha(part),
            }
            metadata = {**query, "name": name, "size": len(part)}
            try:
                with self.fetch(
                    "/service/chunk?" + parse.urlencode(query),
                    part,
                    {"Content-Type": "application/octet-stream"},
                ) as response:
                    receipt = json.load(response)
                    if receipt["offset"] != offset + len(part):
                        raise ValueError("分块位置不符")
                    offset = receipt["offset"]
            except (OSError, ValueError, KeyError) as exc:
                if self.journal:
                    self.journal.add(
                        "file",
                        "POST /service/chunk",
                        metadata,
                        {"error": "分块上传失败"},
                        getattr(exc, "code", 502),
                    )
                raise
            if self.journal:
                self.journal.add(
                    "file", "POST /service/chunk", metadata, receipt, response.status
                )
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
        self.journals = {
            (session, service): Journal(client, session)
            for session, clients in self.users.items()
            for service, client in clients.items()
        }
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
        if url.path in ("/", "/app.js", "/journal.js"):
            self.begin(
                "text/html; charset=utf-8"
                if url.path == "/"
                else "text/javascript; charset=utf-8"
            )
            return self.wfile.write(
                Path(__file__)
                .with_name("index.html" if url.path == "/" else url.path[1:])
                .read_bytes()
            )
        if url.path == "/services":
            return self.reply(list(clients))
        service = params.pop("service")
        client = copy(clients[service])
        journal = self.server.journals[jar["demo"].value, service]
        client.journal = self.journal = journal
        if self.command == "GET" and url.path == "/journal":
            if "seq" not in params:
                return self.reply(journal.page(params))
            data = journal.detail(int(params["seq"]))
            if data is None:
                return self.reply({"error": "记录已过期"}, 404)
            self.begin("application/json")
            return self.wfile.write(data)
        if self.command == "POST":
            size = int(self.headers["Content-Length"])
            if not 0 <= size <= 64 * 1024 * 1024:
                return self.send_error(413)
            body = self.rfile.read(size)
            if url.path == "/upload":
                return self.reply(
                    journal.clean(client.upload(params["name"], body, params["key"]))
                )
            op = url.path.removeprefix("/api/")
            if not url.path.startswith("/api/") or op not in OPERATIONS:
                return self.send_error(404)
            return self.reply(journal.clean(client.rpc(op, **json.loads(body))))
        if url.path in ("/events", "/file"):
            kind = url.path[1:]
            query = {"request_id": params["request_id"]}
            if kind == "events":
                query["cursor"] = self.headers.get(
                    "Last-Event-ID", params.get("cursor", "0")
                )
            else:
                query.update(
                    file_id=params["file_id"], revision=int(params["revision"])
                )
            method = "GET /service/" + kind
            metadata = {**query, **client.context}
            channel = "sse" if kind == "events" else kind
            try:
                upstream = client.stream(kind, **query)
            except OSError as exc:
                journal.add(
                    channel,
                    method,
                    metadata,
                    {"error": "连接失败"},
                    getattr(exc, "code", 502),
                )
                raise
            with upstream:
                if kind == "events":
                    journal.add(
                        channel,
                        method,
                        metadata,
                        {"media_type": "text/event-stream"},
                        upstream.status,
                    )
                    self.begin("text/event-stream")
                    return self.events(upstream, metadata)
                body = upstream.read()
                digest = hashlib.sha256(body).hexdigest()
                if upstream.headers["ETag"] != '"' + digest + '"':
                    journal.add(channel, method, metadata, {"error": "摘要不符"}, 502)
                    return self.send_error(502)
                journal.add(
                    channel,
                    method,
                    metadata,
                    {
                        "size": len(body),
                        "sha256": digest,
                        "media_type": upstream.headers.get_content_type(),
                    },
                    upstream.status,
                )
                self.begin(
                    "application/octet-stream",
                    **{"Content-Disposition": "attachment", "ETag": '"' + digest + '"'},
                )
                return self.wfile.write(body)
        self.send_error(404)

    def events(self, upstream, metadata):
        # Host sends JSON data, including named events unknown to the current UI.
        fields, lines = {}, []
        for line in upstream:
            raw = line.decode("utf8").rstrip("\r\n")
            if raw:
                field, _, value = raw.partition(":")
                value = value.removeprefix(" ")
                if field in ("id", "event"):
                    fields[field] = self.journal.clean(value)
                elif field == "data":
                    lines.append(value)
                continue
            if lines:
                try:
                    data = self.journal.clean(json.loads("\n".join(lines)))
                except ValueError:
                    return
                self.journal.add(
                    "sse",
                    fields.get("event", "message"),
                    metadata,
                    {**fields, "data": data},
                )
                for k, v in fields.items():
                    self.wfile.write(f"{k}: {v}\n".encode())
                self.wfile.write(b"data: " + json.dumps(data).encode() + b"\n\n")
            else:
                self.wfile.write(b":\n\n")
            self.wfile.flush()
            fields, lines = {}, []

    def do_GET(self):
        try:
            self.handle_site()
        except (BrokenPipeError, ConnectionResetError):
            pass
        except (ValueError, KeyError, TypeError, OSError) as exc:
            detail = "请求失败，请检查服务或访问授权"
            if (
                isinstance(exc, ValueError)
                and exc.args
                and isinstance(exc.args[0], dict)
            ):
                detail = self.journal.clean(exc.args[0].get("message", detail))
            self.reply({"error": detail}, 403)

    do_POST = do_GET
