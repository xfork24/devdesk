"""Credential loading for loopback test Hosts and explicitly authorized remote probes."""
import json
import os
from pathlib import Path
from urllib.parse import urlsplit


def access_payload(origin):
    explicit = os.environ.get("DEVDESK_VERIFY_ACCESS_TOKEN")
    if explicit:
        return {"access_token": explicit}
    host = urlsplit(origin)
    if host.hostname not in ("127.0.0.1", "::1", "localhost"):
        raise ValueError("Set DEVDESK_VERIFY_ACCESS_TOKEN for a remote test Host")
    home = Path(os.environ["LOCALAPPDATA"]) if os.name == "nt" else Path.home()
    port = host.port or (443 if host.scheme == "https" else 80)
    return {"access_token": (home / ".devdesk-host-auth" / f"{port}.token").read_text().strip()}


def session_body(origin):
    return json.dumps(access_payload(origin)).encode()
