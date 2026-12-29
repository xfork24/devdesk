"""The run's Host: how it is started, and a small RPC client that knows each project's domain."""
import http.cookiejar
import json
import os
import shutil
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request
import uuid

from scenario import ROOT

sys.path.insert(0, str(ROOT / "tests/support"))
from host_session import session_body  # noqa: E402

SERVICE = "domain-onboarding.lifecycle"
DOMAINS = {"onboarding": "domain-onboarding", "software": "software-development"}
KEYS = os.path.expanduser(os.environ.get("DEVDESK_E2E_KEYS", "~/.devdesk-e2e"))


# What agents and trials read from the checkout while the Host runs.
FROZEN = ("sdk", "schemas", "kernel", "web")


def freeze(run, source=ROOT):
    """Copy what a running Host reads from the checkout. Edits reach the run at the next Host start only.

    Each start gets a path of its own below a directory that stays: Docker Desktop goes on seeing
    the deleted directory under a path that was removed and made again, and no sandbox can mount it.
    """
    earlier = list(run.toolchains.iterdir()) if run.toolchains.exists() else []
    for old in earlier:
        shutil.rmtree(old, ignore_errors=True)
    copy = run.toolchains / uuid.uuid4().hex[:8]
    copy.mkdir(parents=True)
    for name in FROZEN:
        target = copy / name
        if sys.platform != "darwin" or subprocess.run(["cp", "-cR", str(source / name), str(target)], check=False).returncode:
            shutil.copytree(source / name, target, symlinks=True, dirs_exist_ok=True)
    return copy


def browser(web):
    """The Chromium of this checkout's Playwright, which the page check of a trial opens."""
    return subprocess.run(["node", "-p", "require('./node_modules/playwright').chromium.executablePath()"],
                          cwd=web, capture_output=True, text=True, check=True).stdout.strip()


def command(run):
    frozen = freeze(run)
    env = {**os.environ, "CARGO_PROFILE_DEV_OPT_LEVEL": "2", "DEVDESK_SDK": str(frozen / "sdk/domain"),
           "DEVDESK_TRIAL_WEB_ROOT": str(frozen / "web"), "DEVDESK_TRIAL_BROWSER_BIN": browser(ROOT / "web"),
           "DEVDESK_PYTHON": str(ROOT / ".venv/bin/python"), "DEVDESK_DOMAIN_SIGN_KEY": f"{KEYS}/publisher.ed25519.pem"}
    env.pop("DEVDESK_APPROVAL_REHEARSAL", None)
    if run.approval_mode == "silent":
        env["DEVDESK_APPROVAL_REHEARSAL"] = "1"
    env.setdefault("DEVDESK_LOCAL_OCR_MODEL", "glm-ocr:latest")
    return [str(ROOT / "scripts/dev/dev.sh"), "--data", str(run.data), "--port", str(run.port)], env


def listener(port):
    """The process id that serves the port, or None."""
    found = subprocess.run(["lsof", "-nP", f"-tiTCP:{port}", "-sTCP:LISTEN"], capture_output=True, text=True).stdout.split()
    return int(found[0]) if found else None


class Client:
    def __init__(self, run):
        self.run, self.base = run, f"http://127.0.0.1:{run.port}"
        self.http = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
        self._send("/session", session_body(self.base))
        self.epochs = {side: self.call("query.domain.active", domain_id=domain)["epoch"] for side, domain in DOMAINS.items()}

    def _send(self, path, body, timeout=300):
        headers = {"Content-Type": "application/json", "Origin": self.base, "X-DevDesk-Client": "script"}
        try:
            with self.http.open(urllib.request.Request(self.base + path, data=body, headers=headers), timeout=timeout) as reply:
                return json.loads(reply.read() or b"{}")
        except urllib.error.HTTPError as error:
            raise RuntimeError(f"HTTP {error.code} {path}: {error.read()[:500]!r}") from error

    def call(self, method, side=None, **params):
        if side:
            params = {"project_id": self.run.projects[side], "domain_epoch": self.epochs[side], **params}
        reply = self._send("/rpc", json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).encode())
        if "error" in reply:
            raise RuntimeError(f"{method}: {json.dumps(reply['error'], ensure_ascii=False)[:1500]}")
        return reply["result"]

    def upload(self, side, name, data, digest):
        begun = self.call("material.begin", side, command_id=str(uuid.uuid4()), purpose="reference",
                          name=name, size=len(data), sha256=digest(data))
        offset = begun["offset"]
        while offset < len(data):
            part = data[offset:offset + begun["chunk_size"]]
            query = (f"project_id={self.run.projects[side]}&upload_id={begun['upload_id']}&offset={offset}"
                     f"&sha256={digest(part)}&domain_epoch={self.epochs[side]}")
            request = urllib.request.Request(f"{self.base}/materials/chunk?{query}", data=part, method="POST",
                                             headers={"Origin": self.base})
            with self.http.open(request, timeout=120) as reply:
                offset = json.loads(reply.read())["offset"]
        return self.call("material.commit", side, upload_id=begun["upload_id"])


class Applicant:
    """Somebody who applies from outside the Host with a service grant.

    An interactive run needs two people, because nobody may sign the gates of their own request:
    this one applies and answers, the operator of the Host signs. The grant stays in the run's folder.
    """
    def __init__(self, client):
        self.client, kept = client, client.run.home / "applicant.token"
        self.context = {"project_id": client.run.projects["onboarding"], "service": SERVICE, "version": 1}
        if not kept.exists():
            entry = {"service": SERVICE, "version": 1}
            client.call("service.publish", "onboarding", **entry, enabled=True)
            token = client.call("service.grant", "onboarding", **entry, source="site", subject="applicant", role="requester")["token"]
            kept.touch(mode=0o600)
            kept.write_text(token)
        self.token = kept.read_text().strip()

    def _send(self, path, body, kind="application/json"):
        request = urllib.request.Request(self.client.base + path, data=body, headers={
            "Authorization": f"Bearer {self.token}", "Content-Type": kind})
        with urllib.request.urlopen(request, timeout=120) as reply:
            return json.loads(reply.read())

    def call(self, method, **params):
        reply = self._send("/rpc", json.dumps({"jsonrpc": "2.0", "id": 1, "method": method,
                                               "params": {**params, **self.context}}).encode())
        if "error" in reply:
            raise RuntimeError(f"{method}: {json.dumps(reply['error'], ensure_ascii=False)[:1500]}")
        return reply["result"]

    def upload(self, name, data, digest):
        key = str(uuid.uuid4())
        begun = self.call("service.upload.begin", command_id=key, purpose="input", name=name, size=len(data), sha256=digest(data))
        offset = begun["offset"]
        while offset < len(data):
            part = data[offset:offset + begun["chunk_size"]]
            query = urllib.parse.urlencode({**self.context, "upload_id": begun["upload_id"], "offset": offset, "sha256": digest(part)})
            offset = self._send(f"/service/chunk?{query}", part, "application/octet-stream")["offset"]
        # An outside caller names a file by its identifier; only the workbench may pass a whole reference.
        return self.call("service.upload.commit", upload_id=begun["upload_id"], command_id=key)["file_id"]
