"""Temporary GLM bindings for a signed macOS release on a dedicated, private test root."""

import hashlib
import os
import re
import subprocess
import sys
from uuid import uuid4

from probe_credentials import TRIALS, UUID

HARNESS = {"pi", "dsh", "zcode", "opencode"}


def service(out):
    root = (out / "data/core").resolve(strict=True)
    if not (
        sys.platform == "darwin"
        and out.is_relative_to(TRIALS)
        and out != TRIALS
        and out / "data/core" == root
        and out.stat().st_uid == os.geteuid()
        and not out.stat().st_mode & 0o077
        and (root / "global.sqlite3").is_file()
    ):
        raise ValueError("Expected an isolated macOS release trial")
    return "devdesk." + hashlib.sha256(os.fsencode(root)).hexdigest()


def get_glm(path):
    if (
        path.is_symlink()
        or not path.is_file()
        or path.stat().st_mode & 0o077
        or path.stat().st_uid != os.geteuid()
    ):
        raise ValueError("A private user-owned file is required")
    values = {}
    for row in path.read_text().splitlines():
        key, _, value = row.strip().removeprefix("export ").partition("=")
        name = key.strip().replace("-", "_").upper()
        if name in {"GLM_API_KEY", "ZAI_CODING_CN_API_KEY", "ZHIPU_API_KEY"}:
            values[name] = value.strip().strip("\"'")
    for key in ("ZAI_CODING_CN_API_KEY", "GLM_API_KEY", "ZHIPU_API_KEY"):
        if key in values and re.fullmatch(r"[!-~]{8,4096}", values[key]):
            return values[key]
    raise ValueError("No GLM test credential")


def validate(item, root):
    svc, _, account = item.partition(":")
    if (
        svc != service(root)
        or not UUID.fullmatch(account[-36:])
        or account[:-36] not in {f"{h}-zai-coding-cn-api-key-" for h in HARNESS}
    ):
        raise ValueError("Not a test-specific GLM vault reference")
    return svc, account


def configure(client, out, path, harnesses, created, *, resume=False):
    """Use the exact public Settings RPC and keep only the test root's new handles."""
    if not re.fullmatch(r"http://127\.0\.0\.1:[1-9]\d*", client.url) or client.rpc(
        "query.workspace"
    ).get("data_root") != str(out / "data/core"):
        raise ValueError("Wrong Host data root")
    service(out)
    providers = [
        h
        for h in sorted(HARNESS)
        if any(ref.startswith("builtin-harness-" + h + "-") for ref in harnesses)
    ]
    for h in providers:
        provider = "zai-coding-cn" if h == "dsh" else h + "-zai-coding-cn"
        target = {"provider": h, "model_provider": provider}
        old = client.rpc("credentials.status", target)
        revision = old["credential_version"]["revision"]
        if revision:
            # Re-provision only an empty binding in this same private release root.
            # A previously configured credential must never be replaced or removed.
            _, prior = validate(old["reference"], out)
            if not resume or not prior.startswith(h + "-"):
                raise ValueError("Unexpected prior binding")
        if (
            old["configured"]
            or not old["available"]
            or old["storage"] != "macos_keychain"
            or old["provider_ref"] != f"builtin-model-provider-{provider}:1"
        ):
            raise ValueError("Fresh unconfigured test provider required")
        [source] = client.rpc(
            "query.configuration_records", {"refs": [old["provider_ref"]]}
        )["records"]
        if source["data"]["endpoint"] != "https://open.bigmodel.cn/api/coding/paas/v4":
            raise ValueError("Unexpected GLM provider endpoint")
        saved = client.rpc(
            "credentials.configure",
            {
                **target,
                "command_id": str(uuid4()),
                "expected_revision": revision,
                "provider_ref": old["provider_ref"],
                "api_key": get_glm(path),
            },
        )
        _, account = validate(saved["reference"], out)
        created.append(saved["reference"])
        if (
            not account.startswith(h + "-")
            or not saved["configured"]
            or saved["credential_version"]["revision"] != revision + 1
            or not client.rpc("credentials.check", target)["authorized"]
        ):
            raise ValueError("Missing test credential receipt")


def cleanup(out, created):
    """Remove only exact references returned by this process. No secret output or lookups."""
    if (out / "ready.json").exists():
        raise ValueError("Stop this test Host first")
    failed = 0
    for item in created:
        svc, account = validate(item, out)

        def command(action, svc=svc, account=account):
            return subprocess.run(
                [
                    "/usr/bin/security",
                    action + "-generic-password",
                    "-s",
                    svc,
                    "-a",
                    account,
                ],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                timeout=20,
                check=False,
            ).returncode

        if command("delete") not in (0, 44) or command("find") != 44:
            failed += 1
    if failed:
        raise RuntimeError(f"{failed} test credentials require cleanup")
