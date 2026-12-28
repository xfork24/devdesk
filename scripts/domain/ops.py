"""Restricted Control health and request summaries, revision-checked pause/resume."""

import argparse
import json
import runpy
from pathlib import Path
from urllib.parse import urlsplit
from urllib.request import Request, build_opener

helpers = runpy.run_path(str(Path(__file__).with_name("sync_evidence.py")))


def connect(config):
    """The address of a Control, its RPC, and a client that follows no redirect."""
    profile = helpers["read"](config)
    url = profile["endpoint"].rstrip("/")
    parsed = urlsplit(url)
    if (
        parsed.username
        or not parsed.hostname
        or parsed.query
        or parsed.fragment
        or not (
            parsed.scheme == "https"
            or parsed.scheme == "http"
            and parsed.hostname in {"127.0.0.1", "::1"}
        )
    ):
        raise ValueError("require protected endpoint")
    http = build_opener(helpers["NoRedirect"])

    def call(method, **args):
        body = json.dumps(
            {"method": "service." + method, "params": dict(profile["scope"], **args)}
        ).encode()
        req = Request(
            url + "/rpc",
            data=body,
            headers={
                "Authorization": "Bearer " + profile["token"],
                "Content-Type": "application/json",
            },
        )
        with http.open(req, timeout=8) as res:
            return json.load(res)["result"]

    return url, call, http


def inspect(config, request_id=None, change=None, revision=None, command=None):
    url, call, http = connect(config)
    out = {}
    for probe in ("live", "health"):
        with http.open(url + "/" + probe, timeout=4) as response:
            out[probe] = response.status
    if change:
        if revision is None or not command or change not in ("pause", "resume"):
            raise ValueError("command id and expected revision required")
        out["receipt"] = call(
            "admission",
            paused=change == "pause",
            command_id=command,
            expected_revision=revision,
        )
    out["service"] = call("health")
    if request_id:
        out["request"] = call("diagnostics", request_id=request_id)
    return out


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("config", type=Path)
    p.add_argument("--request-id")
    p.add_argument("--change", choices=("pause", "resume"))
    p.add_argument("--revision", type=int)
    p.add_argument("--command")
    print(json.dumps(inspect(**vars(p.parse_args())), indent=2))
