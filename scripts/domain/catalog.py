"""Read-only comparison of private Control files. Never print deployment secrets."""

import argparse
import hashlib
import json
import os
import re
import stat
from pathlib import Path


def private(path):
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW)) as stream:
        info = os.fstat(stream.fileno())
        if (
            not stat.S_ISREG(info.st_mode)
            or info.st_mode & 0o077
            or info.st_uid != os.geteuid()
        ):
            raise ValueError("private deployment required")
        return json.load(stream)


def target_identities(routes):
    """Whom each target settles for, and the first key of its lineage. See saga/wire.rs."""
    if not isinstance(routes, dict):
        return None
    fields = (
        "target",
        "scope",
        "merchant",
        "account",
        "recipient",
        "binding",
        "generation",
    )
    return {
        name: [route.get(field) for field in fields]
        + [(route.get("lineage") or [route])[0]["public_key"]]
        for name, route in routes.items()
    }


def policy_digest(config):
    fields = (
        "tokens",
        "webhook",
        "transaction_targets",
        "saga_targets",
        "agents",
        "control_policy",
        "trusted_keys",
        "authorized_digests",
        "dependencies",
        "digest",
        "revoked_digests",
    )
    extra = (
        "capability_snapshot",
        "internal_services",
        "agent_providers",
        "require_execution_v1",
        "strict_trust",
        "managed_release",
        "recovery_only",
    )
    if any(field in config for field in extra):
        fields += extra
    if not isinstance(config.get("control_policy"), dict):
        raise TypeError("control policy required")
    config = dict(config, saga_targets=target_identities(config.get("saga_targets")))
    raw = json.dumps(
        [config.get(field) for field in fields],
        separators=(",", ":"),
        sort_keys=True,
        ensure_ascii=False,
        allow_nan=False,
    )
    return hashlib.sha256(raw.encode()).hexdigest()


def preview(config):
    main = private(config)
    members = {"": main}
    if len(main.get("catalog", {})) > 63:
        raise ValueError("catalog capacity")
    for alias, name in main.get("catalog", {}).items():
        if (
            not re.fullmatch("[A-Za-z0-9_-]{1,64}", alias)
            or not Path(name).is_absolute()
        ):
            raise ValueError("invalid entry")
        item = private(name)
        if "catalog" in item:
            raise ValueError("nested catalog")
        members[alias] = item
    result = {}
    routes = set()
    scopes = set()
    authority = {}
    for alias, v in members.items():
        route = (v["tenant"], v["project_id"], v["service"], v["version"])
        scope = (v["tenant"], v["namespace"])
        if route in routes or scope in scopes:
            raise ValueError("duplicate deployment")
        routes.add(route)
        scopes.add(scope)
        if "arbitration" in v:
            group = v["arbitration"]
            writer = (group["system_id"], group["database"])
            if writer != authority.setdefault(group["space"], writer):
                raise ValueError("multiple arbitration writers")
        if not v.get("transaction_only"):
            if v["digest"] not in v["packages"]:
                raise ValueError("missing active package")
            for key, path in v["packages"].items():
                if hashlib.sha256(Path(path).read_bytes()).hexdigest() != key:
                    raise ValueError("artifact mismatch")
        result[alias] = {
            k: v.get(k)
            for k in (
                "tenant",
                "project_id",
                "service",
                "version",
                "namespace",
                "digest",
                "managed_release",
                "generation",
                "paused",
            )
        }
    return result


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("config", type=Path)
    p.add_argument("--against", type=Path)
    p.add_argument("--policy-digest", action="store_true")
    args = p.parse_args()
    if args.policy_digest:
        print(policy_digest(private(args.config)))
        raise SystemExit(0)
    new = preview(args.config)
    prior = preview(args.against) if args.against else {}
    print(
        json.dumps(
            {
                "services": new,
                "added": sorted(new.keys() - prior.keys()),
                "removed": sorted(prior.keys() - new.keys()),
                "changed": sorted(
                    k for k in new.keys() & prior.keys() if new[k] != prior[k]
                ),
            },
            indent=2,
        )
    )
