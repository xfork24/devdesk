"""Interrupt a write before commit or drop the acknowledgement after commit.

Only the ephemeral, loopback test writer can be selected. The forwarded bytes
remain in memory and are never persisted. Stop and recheck via another socket.
"""

import contextlib
import select
import socket
import socketserver
import threading
from urllib.parse import urlsplit

from domain_runtime import until


class Gate(socketserver.BaseRequestHandler):
    def handle(self):
        try:
            upstream = socket.create_connection(self.server.address, timeout=10)
        except ConnectionRefusedError:
            # A killed primary is expected to reject its old generation.
            return
        with upstream as postgres:
            for channel in [self.request, postgres]:
                channel.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            scanned = b""
            pending = False
            with contextlib.suppress(ConnectionError, OSError):
                while True:
                    channels = select.select([self.request, postgres], [], [], 1)[0]
                    for source in channels:
                        data = source.recv(65536)
                        if not data:
                            return
                        if source is self.request:
                            if phase := self.server.phase:
                                scanned += data
                                if phase in scanned:
                                    with self.server.lock:
                                        if (
                                            self.server.phase == phase
                                            and self.server.before
                                        ):
                                            self.server.rolled_back.append(
                                                phase.decode()
                                            )
                                            self.server.phase = None
                                            return
                                        pending = phase
                                scanned = scanned[-128:]
                            postgres.sendall(data)
                        else:
                            if b"COMMIT\0" in data:
                                with self.server.lock:
                                    if pending and self.server.phase == pending:
                                        self.server.seen.append(
                                            self.server.phase.decode()
                                        )
                                        self.server.phase = None
                                        return
                                pending = False
                                scanned = b""
                            self.request.sendall(data)


class Proxy(socketserver.ThreadingTCPServer):
    daemon_threads = True

    def __init__(self, pool):
        super().__init__(("127.0.0.1", 0), Gate)
        dsn = pool.cfg["database"]
        target = urlsplit(dsn)
        assert target.hostname == "127.0.0.1"
        self.address = (target.hostname, target.port)
        self.dsn = dsn.replace(f":{target.port}/", f":{self.server_address[1]}/")
        self.seen = []
        self.rolled_back = []
        self.before = False
        self.phase = None
        self.lock = threading.Lock()
        threading.Thread(target=self.serve_forever, daemon=True).start()
        pool.callback(self.server_close)
        pool.callback(self.shutdown)

    def arm(self, phase, before=False):
        with self.lock:
            assert self.phase is None
            self.before = before
            self.phase = phase.encode()

    def landed(self):
        until(lambda: self.phase is None, 10)
