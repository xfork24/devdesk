"""A request that changes or extends the package an earlier run delivered."""
from host import DOMAINS, SERVICE

LOCAL = "host"  # what the platform calls requests made at its own workbench


def delivered(client, run):
    """The business the earlier request delivered, and its package in the version now in use."""
    got = client.call("service.get", "onboarding", service=SERVICE, version=1, request_id=run.previous)
    if got["status"] != "completed":
        raise SystemExit(f"上一次申请 {run.previous} 还没有完成（{got['status']}），不能接着修改")
    installed = client.call("query.domain.extension_targets", domain_id=DOMAINS["onboarding"], epoch=client.epochs["onboarding"])
    digest = got["result"]["package_digest"]
    names = {row["id"] for row in installed if row["digest"] == digest}
    package = next((row for row in installed if row["id"] in names and row["active"]), None)
    if not package:
        raise SystemExit(f"上一次申请 {run.previous} 交付的领域包没有启用")
    return got["result"]["business_id"], package


def allow(client, run):
    """The operator lets requests made here change this package."""
    _, package = delivered(client, run)
    client.call("service.target", "onboarding", service=SERVICE, version=1, target_domain=package["id"], source=LOCAL, enabled=True)


def request_input(client, run, case):
    """What a follow-up states beside the request text. The Host accepts `previous_request_id` for the same business only."""
    business, package = delivered(client, run)
    changed = case["input"]["intent"] == "modify"
    return {**case["input"], "target": {"business_id": business if changed else case["business"], "baseline_ref": package["digest"]},
            **({"previous_request_id": run.previous} if changed else {}),
            "repository_request": {"mode": "reuse", "repository": run.repository, "private": True}}
