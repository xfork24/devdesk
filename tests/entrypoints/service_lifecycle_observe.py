"""Read-only loopback observer for one synthetic live acceptance request."""

import argparse
import json
import os
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

from domain_services import SITE
from server import HIDDEN, PRIVATE, UNSAFE
from service_lifecycle_live import check_root, load, trial_root, visit_as

ASSETS = SITE


def public(value):
    if isinstance(value, dict):
        return {k: HIDDEN if PRIVATE.search(k) else public(v) for k, v in value.items()}
    if isinstance(value, list):
        return [public(x) for x in value]
    if isinstance(value, str):
        return UNSAFE.sub(HIDDEN, value)
    return value


def lines(f):
    if f.is_file():
        with f.open() as source:
            for line in source:
                if line.endswith("\n"):
                    yield json.loads(line)


class Journal:
    def __init__(self, out, store):
        self.out = out
        self.rid = load(out / "request.json")["request_id"]
        self.lock = threading.Lock()
        self.store = store
        self.entries = []
        self.rpc_offset = 0
        self.by_id = {}
        self.events = 0
        self.seen = set()
        self.latest = {}
        self.error = False
        self.snapshot_at = None
        self.add(
            "business",
            "service.submit",
            0,
            {
                "input": load(out / "submission.json"),
                "receipt": load(out / "request.json"),
            },
            key="submit",
        )
        self.sync()

    def add(self, kind, label, at, data, key=None):
        raw = json.dumps(data, ensure_ascii=False).encode()
        with self.lock:
            if key is not None and key in self.seen:
                return
            if key is not None:
                self.seen.add(key)
            idx = len(self.entries)
            loc = self.store.seek(0, os.SEEK_END)
            self.store.write(raw)
            row = {
                "id": idx,
                "kind": kind,
                "label": label,
                "at": at,
                "seq": data.get("seq"),
            }
            self.entries.append((row, loc, len(raw)))
            if kind == "event":
                self.events = data["seq"]
                if self.events == 1:
                    self.by_id["initial"] = idx
                    self.entries[0][0]["at"] = at
                iid = (data.get("detail") or {}).get("interaction_id")
                if iid:
                    self.by_id.setdefault(iid, {})[label] = idx
            elif kind == "business" and key != "submit":
                row["interaction"] = key

    def sync(self):
        for row in lines(self.out / "responses.ndjson"):
            if row.get("request_id") == self.rid:
                self.add(
                    "business",
                    "service.respond · " + row["action"],
                    0,
                    row,
                    row["interaction_id"],
                )
        log = self.out / "website-rpc.ndjson"
        if not log.is_file():
            return
        with log.open("rb") as stream:
            stream.seek(self.rpc_offset)
            for line in iter(stream.readline, b""):
                if not line.endswith(b"\n"):
                    break
                row = json.loads(line)
                self.rpc_offset = stream.tell()
                if row["request"]["params"].get("request_id") == self.rid:
                    self.add(
                        "rpc",
                        row["request"]["method"],
                        row["time_ms"],
                        row,
                        row["request"]["id"],
                    )

    def exchange(self, body, result):
        if body["params"].get("request_id") == self.rid:
            self.add(
                "rpc",
                body["method"],
                int(time.time() * 1000),
                {"request": body, "response": result},
                body["id"],
            )

    def fetch(self, idx):
        _row, addr, count = self.entries[idx]
        self.store.seek(addr)
        return public(json.loads(self.store.read(count)))

    def query(self, q):
        with self.lock:
            if "id" in q:
                idx = int(q["id"])
                if not 0 <= idx < len(self.entries):
                    raise ValueError()
                item = self.fetch(idx)
                if self.entries[idx][0]["kind"] == "business":
                    if idx == 0:
                        if self.events:
                            item["event"] = self.fetch(self.by_id["initial"])
                    else:
                        links = self.by_id.get(item["interaction_id"], {})
                        item = {
                            "answer_record": item,
                            "events": [self.fetch(i) for i in links.values()],
                        }
                return item
            kind = q.get("kind", "business")
            prefix = q.get("filter", "").lower().strip()
            rows = []
            totals = {"event": 0, "business": 0, "rpc": 0}
            for row, *_ in self.entries:
                totals[row["kind"]] += 1
                if row["kind"] != kind or (
                    prefix
                    and prefix not in row["label"].lower()
                    and str(row["seq"]) != prefix
                ):
                    continue
                if row.get("interaction"):
                    links = self.by_id.get(row["interaction"], {})
                    if links:
                        row["at"] = self.entries[max(links.values())][0]["at"]
                rows.append(row)
            if q.get("order") != "asc":
                rows.reverse()
            offset = max(0, int(q.get("offset", "0")))
            return {
                "total": len(rows),
                "counts": totals,
                "rows": rows[offset : offset + 30],
                "snapshot": self.latest,
                "snapshot_at": self.snapshot_at,
                "reconnecting": self.error,
            }


def serve(root, out, port, *, snapshot=False):
    trial_root(root)
    with tempfile.TemporaryFile() as store:
        run(root, out, port, Journal(out, store), snapshot=snapshot)


def run(root, out, port, journal, *, snapshot=False):
    events_path = out / "website-events.ndjson"
    latest_path = out / "observer-snapshot.json"
    if snapshot:
        path = max(
            (p for p in (latest_path, out / "snapshot.json") if p.is_file()),
            key=lambda p: p.stat().st_mtime_ns,
        )
        data = load(path)
        if data["request_id"] != journal.rid:
            raise ValueError("snapshot request mismatch")
        journal.latest = public(data)
        journal.snapshot_at = path.stat().st_mtime_ns // 1_000_000
    else:
        root, client = check_root(root)
        scope = load(root / "lifecycle/scope.json")
    for event in lines(events_path):
        if event["request_id"] != journal.rid or event["seq"] != journal.events + 1:
            raise ValueError("event order or request mismatch")
        if snapshot and event["seq"] > data["cursor"]:
            break
        journal.add("event", event["type"], event["time_ms"], event)
    stopped = threading.Event()

    def alive():
        return (
            (root / "host/ready.json").exists()
            and not (out / "stop-observer").exists()
            and not stopped.is_set()
        )

    def replay():
        while alive():
            try:
                with (
                    visit_as(client, scope) as person,
                    person.stream(
                        "events", request_id=journal.rid, cursor=journal.events
                    ) as stream,
                ):
                    start = time.monotonic()
                    for line in stream:
                        if not alive() or time.monotonic() - start > 720:
                            break
                        if not line.startswith(b"data:"):
                            continue
                        e = json.loads(line[5:])
                        if (
                            e["request_id"] != journal.rid
                            or e["seq"] != journal.events + 1
                        ):
                            raise ValueError("event order")
                        with events_path.open("a") as stream_out:
                            stream_out.write(
                                json.dumps(public(e), ensure_ascii=False) + "\n"
                            )
                        journal.add("event", e["type"], e["time_ms"], e)
                        if e["type"] in (
                            "request.completed",
                            "request.cancelled",
                            "request.failed",
                        ):
                            return
            except (RuntimeError, KeyError, OSError, ValueError):
                if alive():
                    stopped.wait(4)

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            url = urlsplit(self.path)
            if (
                self.headers.get("Host") != host
                or self.headers.get("Origin", "http://" + host) != "http://" + host
                or (
                    self.headers.get("Sec-Fetch-Site") == "cross-site"
                    and self.headers.get("Sec-Fetch-Mode") != "navigate"
                )
            ):
                return self.send_error(403)
            if url.path in ("/", "/observe.js"):
                js = url.path != "/"
                body = (ASSETS / ("observe.js" if js else "observe.html")).read_bytes()
                mime = "text/javascript" if js else "text/html"
            elif url.path == "/records":
                try:
                    body = json.dumps(
                        journal.query(
                            {k: v[0] for k, v in parse_qs(url.query).items()}
                        ),
                        ensure_ascii=False,
                    ).encode()
                except (KeyError, ValueError, IndexError):
                    return self.send_error(404)
                mime = "application/json"
            else:
                return self.send_error(404)
            self.send_response(200)
            self.send_header(
                "Content-Security-Policy",
                "default-src 'none'; style-src 'unsafe-inline'; script-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'",
            )
            self.send_header("Content-Type", mime + "; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.send_header("X-Content-Type-Options", "nosniff")
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(body)

    with ThreadingHTTPServer(("127.0.0.1", port), Handler) as server:
        host = "127.0.0.1:" + str(server.server_port)
        server.timeout = 1
        print("http://" + host + "/", flush=True)
        if snapshot:
            while not (out / "stop-snapshot-observer").exists():
                server.handle_request()
            return
        t = threading.Thread(target=replay, daemon=True)
        t.start()
        try:
            while alive():
                with visit_as(client, scope) as person:
                    person.on_rpc = journal.exchange
                    start = time.monotonic()
                    latest = 0
                    while alive() and time.monotonic() - start < 720:
                        if time.monotonic() - latest > 10:
                            try:
                                current = person.rpc("get", request_id=journal.rid)
                                journal.sync()
                                journal.latest = public(current)
                                temp = latest_path.with_suffix(".tmp")
                                temp.write_text(
                                    json.dumps(journal.latest, ensure_ascii=False)
                                )
                                temp.replace(latest_path)
                                journal.error = False
                            except (RuntimeError, KeyError, OSError, ValueError):
                                journal.error = True
                            latest = time.monotonic()
                        server.handle_request()
        finally:
            stopped.set()
            t.join(6)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--engineering-root", type=Path, required=True)
    p.add_argument("--case", choices=["A", "B", "C", "D"], default="A")
    p.add_argument(
        "--snapshot",
        action="store_true",
        help="Read only saved site records, without any Host connection or grants",
    )
    p.add_argument(
        "--port",
        type=int,
        default=52435,
        help="Loopback observer port (0 for a parallel trial)",
    )
    args = p.parse_args()
    serve(
        args.engineering_root,
        args.engineering_root / "lifecycle" / args.case,
        args.port,
        snapshot=args.snapshot,
    )
