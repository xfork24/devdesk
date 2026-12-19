#!/usr/bin/env python3
"""External-platform contract on a real Host: token rotation, grant listing, the event feed,
throttling of failed tokens and the outbound webhook registration rules.

Webhook delivery to a public HTTPS endpoint cannot be exercised on loopback (the outbound client
refuses non-public addresses by design), so this script covers registration and refusal only.
"""

import argparse
import json
import tempfile
import time
from pathlib import Path
from urllib import error, request

from domain_services import REPORT, activate, start, stop, uid
from workbench_release import Client


def feed(host, token, scope, cursor=0, wait=0):
    query = "&".join(
        f"{k}={v}"
        for k, v in {
            "project_id": scope["project_id"],
            "service": scope["service"],
            "version": scope["version"],
            "cursor": cursor,
            "wait": wait,
        }.items()
    )
    req = request.Request(
        host + "/service/feed?" + query,
        headers={"Authorization": "Bearer " + token, "X-DevDesk-Error-Version": "2"},
    )
    with request.urlopen(req, timeout=60) as response:
        return json.load(response)


def status_of(host, token, scope):
    try:
        feed(host, token, scope)
        return 200
    except error.HTTPError as exc:
        return exc.code


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--report", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="platform-") as data:
        process, origin = start(args.host.resolve(), Path(data) / "data", None, args.out)
        try:
            admin = Client(origin, timeout=90)
            scope = activate(admin, args.report, REPORT)
            grant = admin.call(
                "service.grant", **scope, source="site", subject="alice", role="requester"
            )
            old = grant["token"]
            assert status_of(origin, old, scope) == 200
            page = feed(origin, old, scope)
            assert page["next_cursor"] >= 0 and isinstance(page["items"], list)
            print("PASS B2 feed answers with a cursor page", flush=True)

            # Rotation: both tokens work during the overlap, the old one never rotates twice.
            rotated = admin.call(
                "service.rotate", **scope, grant_id=grant["grant_id"], overlap_seconds=3600
            )
            new = rotated["token"]
            assert new != old
            assert status_of(origin, old, scope) == 200
            assert status_of(origin, new, scope) == 200
            try:
                admin.call("service.rotate", **scope, grant_id=grant["grant_id"])
            except RuntimeError:
                pass
            else:
                raise AssertionError("a token was rotated twice")
            listing = admin.call("service.grants", **scope)
            rows = {row["grant_id"]: row for row in listing["items"]}
            assert rows[grant["grant_id"]]["rotated_to"] == rotated["grant_id"]
            assert all("token" not in row for row in rows.values())
            print("PASS B3 rotation overlap, single rotation, listing without secrets", flush=True)

            # Throttling: ten bad attempts on one token, then 429 with Retry-After; the valid
            # tokens are unaffected.
            codes = [status_of(origin, "ds_bad_" + "x" * 40, scope) for _ in range(12)]
            assert codes[-1] == 429, codes
            assert status_of(origin, new, scope) == 200
            print("PASS B3 failed-token throttle leaves valid tokens alone", flush=True)

            # Webhook registration rules.
            def refused(url):
                try:
                    admin.call(
                        "service.webhook_create", **scope, url=url, source="site"
                    )
                except RuntimeError:
                    return True
                return False

            assert refused("http://example.com/hook"), "plain http must be refused"
            assert refused("https://127.0.0.1/hook"), "loopback must be refused"
            assert refused("https://169.254.169.254/latest"), "metadata address refused"
            assert refused("https://user:pw@example.com/hook"), "credentials in URL refused"
            hook = admin.call(
                "service.webhook_create",
                **scope,
                url="https://hooks.example.com/devdesk",
                source="site",
            )
            assert hook["secret"] and hook["webhook_id"]
            listed = admin.call("service.webhooks", **scope)
            assert "secret" not in json.dumps(listed)
            admin.call("service.webhook_revoke", **scope, webhook_id=hook["webhook_id"])
            print("PASS B5 webhook registration rules and secret handling", flush=True)
            (args.out / "result.json").write_text(json.dumps({"ok": True, "at": time.time()}))
        finally:
            stop(process)


if __name__ == "__main__":
    main()
