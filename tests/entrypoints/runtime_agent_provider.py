"""E1 strict role and capability provider selection for the live G scenario."""

import json
import os
import subprocess
import time


def declare(manifest):
    main, verify = manifest["services"]
    image = os.environ.get("DEVDESK_AGENT_OCI")
    verify.update(
        resources={
            "execution_v1": {"version": 1, "effects": ["interaction", "complete"]}
        },
        interactions=[{"role": "reviewer", "actions": ["confirm"]}],
    )
    main["resources"]["execution_v1"] = {
        "version": 1,
        "effects": [
            "workflow",
            "call",
            "observe",
            "forward",
            "adopt",
            "wait",
            "complete",
        ],
        "roles": ["registrar"],
        "agents": ["test-registrar"],
        "models": ["oci/" + image if image else "zai-coding-cn/glm-5.3-flash"],
        "tools": ["round.input", "register", "subsequent", "stale-snapshot"],
        "capabilities": ["agent/1"],
        "provider_requirements": {
            "agent": {
                "contract": "agent/1",
                "capabilities": ["classification"],
                "regions": ["cn"],
                "lock": {"revision": "test-v1"},
                "allow_external": True,
                "strategy": "cost",
            }
        },
    }


def configure(pool, model):
    candidate = {
        "contract": "agent/1",
        "capabilities": ["classification"],
        "authorized": True,
        "available": 16,
        "healthy": True,
        "region": "cn",
        "cost_micros": 4,
        "latency_ms": 1000,
        "deployment": "external",
        "revision": "test-v1",
        "model": model,
        "provider": "pi",
    }
    pool.cfg["agent_providers"] = {
        "registrar": {
            "budget_micros": 128,
            "candidates": [
                {**candidate, "region": "outside", "cost_micros": 1},
                {**candidate, "revision": "stale", "cost_micros": 1},
                {**candidate, "healthy": False, "cost_micros": 3},
                candidate,
            ],
        }
    }
    package = pool.cfg["packages"][pool.cfg["digest"]]
    public = {
        k: pool.cfg[k]
        for k in [
            "service",
            "version",
            "agents",
            "agent_providers",
            "internal_services",
        ]
    }
    public.update(strict_trust=True, authorized_digests=[pool.cfg["digest"]])
    path = pool.root / "public-profile"
    args = [pool.host, "--role", "preflight", "--target", path, "--zip", package]
    path.write_text(json.dumps(public))
    manifest = json.loads(subprocess.check_output([*args, "--inventory"]))["inventory"]
    needs = sorted(
        {name for item in manifest["services"].values() for name in item["needs"]}
    )
    public["capability_snapshot"] = {
        "version": 1,
        "source": "test",
        "expires_at": int(time.time() * 1000) + 600000,
        "grants": needs,
    }
    pool.cfg.update(public)
    path.write_text(json.dumps(public))
    assert json.loads(subprocess.check_output(args))["checked"]
    tampered = json.loads(path.read_text())
    tampered["agents"]["registrar"]["tools"]["admin"] = {
        "kind": "atomic",
        "changes": [],
    }
    path.write_text(json.dumps(tampered))
    failed = subprocess.run(args, capture_output=True, text=True, check=False)
    assert failed.returncode and "unavailable_agent_model_or_tool" in failed.stderr, (
        failed.stderr[:300]
    )


def accounting(name, rid):
    sql = f"SELECT json_agg(body) FROM runtime_record WHERE kind='agent_cost' AND body->>'request'='{rid}';"
    rows = json.loads(
        subprocess.check_output(
            ["docker", "exec", name, "psql", "-U", "postgres", "-Atq", "-c", sql]
        )
    )
    assert len(rows) == 2, rows
    for row in rows:
        assert row["reservation"]["charge"] == 4
        assert [v["reason"] for v in row["selection"]["candidates"]] == [
            "boundary",
            "lock",
            "busy",
            "selected",
        ]
    return rows
