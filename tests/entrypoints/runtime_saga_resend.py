"""AT-11: a proxy on the way out delivers every request twice while a dispatch permit is lost.

Between the adapters and each target stands an egress proxy. It sends each request a second time
at the same moment and, when the order is over, delivers all of them once more. The commit of a
dispatch permit is also answered by silence, so the adapter has to look its own permit up again.
"""

import argparse
import http.client
import http.server
import json
import threading
from pathlib import Path

import runtime_saga
from domain_runtime import ROOT, port
from runtime_saga import Order, db, deployment


class Egress(http.server.ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self, pool, number, target):
        super().__init__(("127.0.0.1", number), Forward)
        self.target, self.sent = target, []
        threading.Thread(target=self.serve_forever, daemon=True).start()
        pool.callback(self.server_close)
        pool.callback(self.shutdown)

    def deliver(self, path, headers, body):
        call = http.client.HTTPConnection("127.0.0.1", self.target, timeout=30)
        try:
            call.request("POST", path, body, headers)
            answer = call.getresponse()
            return answer.status, dict(answer.getheaders()), answer.read()
        finally:
            call.close()


class Forward(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        request = (self.path, dict(self.headers), body)
        self.server.sent.append(request)
        again = threading.Thread(target=self.server.deliver, args=request)
        again.start()
        status, headers, answer = self.server.deliver(*request)
        again.join()
        self.send_response(status)
        for name, value in headers.items():
            if name.lower() not in ("transfer-encoding", "content-length", "connection"):
                self.send_header(name, value)
        self.send_header("Content-Length", str(len(answer)))
        self.end_headers()
        self.wfile.write(answer)

    def log_message(self, *_):
        """The targets keep the record of what arrived."""


class Behind(runtime_saga.Target):
    """A target that is reached only through its egress proxy."""

    def __init__(self, pool, directory, name, number, endpoint):
        inside = port()
        self.egress = Egress(pool, number, inside)
        super().__init__(pool, directory, name, inside, endpoint)


def arrivals(pool, key):
    sql = "select op,attempt from arrival where key=? order by rowid"
    return db(pool, "bank", sql, key)


def facts(pool):
    tables = (("bank", "postings"), ("stock", "postings"), ("sales", "postings"))
    rows = {n: db(pool, n, f"select * from {t} order by rowid") for n, t in tables}
    return {**rows, "slots": db(pool, "stock", "select * from slots order by item")}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", type=Path, default=ROOT / "target/debug/devdesk-host")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    runtime_saga.Target = Behind
    with deployment(args) as pool:
        pool.reset()
        one = Order(pool)
        one.approve("reserve")
        one.wait()
        # The permit is stored, its answer never comes back.
        pool.gate.arm("saga.dispatched")
        charge = one.approve("charge")
        pool.gate.landed()
        one.wait()
        seen = arrivals(pool, charge)
        # The first permit is asked about and closed, the second carries the charge: each twice.
        assert sorted(seen) == [("execute", 2)] * 2 + [("query", 1)] * 2, seen
        one.approve("record")
        one.approve("confirm")
        done = one.result("completed")
        assert done["postings"].count(("charge", 10000)) == 1, done
        before = facts(pool)
        late = 0
        for target in pool.targets.values():
            for request in list(target.egress.sent):
                target.egress.deliver(*request)
                late += 1
        assert facts(pool) == before, "a late copy changed the books"
        assert one.snapshot()["status"] == "completed"
        report = {"charge": seen, "postings": done["postings"], "late_copies": late}
        (pool.out / "resend.json").write_text(json.dumps(report, indent=2))
        print("resend: OK", report)


if __name__ == "__main__":
    main()
