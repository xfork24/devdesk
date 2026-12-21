"""Minimal DevDesk Host RPC client for the e2e run (operator session via the local key file)."""
import http.cookiejar
import json
import os
import urllib.error
import urllib.request

PORT = int(os.environ.get("E2E_PORT", "4318"))


class Client:
    def __init__(self, port=PORT):
        self.base = f"http://127.0.0.1:{port}"
        self.jar = http.cookiejar.CookieJar()
        self.opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(self.jar))
        key = open(os.path.expanduser(f"~/.devdesk-host-auth/{port}.token")).read().strip()
        self._post("/session", {"access_token": key})
        self.n = 0

    def _post(self, path, body):
        req = urllib.request.Request(
            self.base + path,
            data=json.dumps(body).encode(),
            headers={"Content-Type": "application/json", "Origin": self.base, "X-DevDesk-Client": "script"},
        )
        try:
            with self.opener.open(req, timeout=300) as r:
                return json.loads(r.read() or b"{}")
        except urllib.error.HTTPError as e:
            raise RuntimeError(f"HTTP {e.code} {path}: {e.read()[:500]!r}")

    def epoch(self):
        return self._raw("query.domain.active", {})["result"]["epoch"]

    def _raw(self, method, params):
        self.n += 1
        return self._post("/rpc", {"jsonrpc": "2.0", "id": self.n, "method": method, "params": params})

    def call(self, method, params=None):
        params = dict(params or {})
        if "project_id" in params and "domain_epoch" not in params and not method.startswith("domain."):
            params["domain_epoch"] = self.epoch()
        out = self._raw(method, params)
        if "error" in out:
            raise RuntimeError(f"{method}: {json.dumps(out['error'], ensure_ascii=False)[:1500]}")
        return out.get("result")


if __name__ == "__main__":
    import sys
    c = Client()
    m = sys.argv[1]
    p = json.loads(sys.argv[2]) if len(sys.argv) > 2 else {}
    print(json.dumps(c.call(m, p), ensure_ascii=False, indent=1)[: int(os.environ.get("MAXC", "6000"))])
