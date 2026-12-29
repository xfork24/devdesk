#!/usr/bin/env python3
"""Which built-in services somebody outside the Host can reach. For a set-up run without a request.

Publishes and grants the public services to an outside subject, tries the same for the internal ones, and
aims an outside token at every service that is not its own. Nothing is submitted.

    python tests/live/service_boundary.py RUN [--out REPORT.json]"""
import argparse
import json
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/e2e/onboarding"))
import scenario  # noqa: E402
from host import DOMAINS, Client  # noqa: E402


def outside(base, token, method, params):
    """One call as the outside process makes it: a bearer token and nothing of the Host's session."""
    request = urllib.request.Request(base + "/rpc", data=json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).encode(),
                                     headers={"Content-Type": "application/json", "Authorization": f"Bearer {token}"})
    try:
        with urllib.request.urlopen(request, timeout=60) as reply:
            answer = json.load(reply)
    except urllib.error.HTTPError as error:
        return False, f"HTTP {error.code}"
    return ("result" in answer), answer.get("error", {}).get("data", {}).get("code", "")


def patiently(*call):
    """The refusals below use up the caller's allowance, so an answer about access is waited for."""
    for _ in range(30):
        reached, code = outside(*call)
        if code != "rate_limited":
            break
        time.sleep(3)
    return reached, code


def attempt(client, method, side, **params):
    try:
        return True, client.call(method, side, **params)
    except RuntimeError as error:
        return False, str(error)[:200]


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("run")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    client = Client(scenario.load(args.run))
    sides = {domain: side for side, domain in DOMAINS.items()}
    services, rows, tokens, grants = [], [], {}, {}
    for domain in client.call("query.domain.services")["domains"]:
        services += [{**service, "side": sides[domain["domain"]]} for service in domain["services"] if domain["domain"] in sides]
    context = {s["id"]: {"project_id": client.run.projects[s["side"]], "service": s["id"], "version": s["version"]} for s in services}
    for service in services:
        name, public = service["id"], not service["internal"]
        entry = {"service": name, "version": service["version"]}
        published, _ = attempt(client, "service.publish", service["side"], **entry, enabled=True)
        granted, answer = attempt(client, "service.grant", service["side"], **entry, source="site", subject="outsider", role="requester")
        rows.append({"check": f"{name} 发布与授权", "passed": published == granted == public, "found": {"published": published, "granted": granted}})
        if granted:
            tokens[name], grants[name] = answer["token"], answer["grant_id"]
    for holder, token in tokens.items():
        for name in context:
            for method in ("service.describe", "service.list_requests"):
                reached, code = patiently(client.base, token, method, context[name])
                rows.append({"check": f"{holder} 的令牌 {method} {name}", "passed": reached == (name == holder), "found": code})
        client.call("service.revoke", sides[holder.rsplit(".", 1)[0]], service=holder, version=1, grant_id=grants[holder])
        reached, code = patiently(client.base, token, "service.describe", context[holder])
        rows.append({"check": f"{holder} 的令牌撤销后立即失效", "passed": not reached, "found": code})
    if args.out:
        args.out.write_text(json.dumps(rows, ensure_ascii=False, indent=2) + "\n")
    failed = [row for row in rows if not row["passed"]]
    print(f"公开 {len(tokens)}，内部 {len(services) - len(tokens)}，检查 {len(rows)}，未通过 {len(failed)}")
    for row in failed:
        print(json.dumps(row, ensure_ascii=False))
    return int(bool(failed) or not tokens)


if __name__ == "__main__":
    sys.exit(main())
