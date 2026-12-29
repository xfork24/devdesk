#!/usr/bin/env python3
"""The signed document extension from review to removal, called through a real Host.

A disposable Host on loopback takes a bundle that `extensions/material-document/build.py` wrote. The script
signs its own copies with keys it creates, so the built bundle stays as it was.

    python tests/live/external_extension.py --host target/debug/devdesk-host --bundle DIR [--out REPORT.json]"""
import argparse
import gzip
import hashlib
import io
import json
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/live"))
from material_operations import Client, Trial, expect, run, start, stop  # noqa: E402

NAME = "material.document"


def key(folder: Path, name: str) -> Path:
    path = folder / f"{name}.pem"
    subprocess.run(["openssl", "genpkey", "-algorithm", "ed25519", "-out", path], check=True, capture_output=True)
    return path


def sign(bundle: Path, pem: Path, name: str) -> dict:
    subprocess.run(["node", ROOT / "extensions/material-document/sign.mjs", bundle, "--key", pem, "--key-id", name,
                    "--publisher", "Acceptance"], check=True, capture_output=True)
    return json.loads((bundle / "extension.sig.json").read_text())


def newer(source: Path, target: Path) -> Path:
    """Version 2 of the bundle: the adapter and the manifest state the new number, the rest is unchanged."""
    shutil.copytree(source, target)
    payload = target / "payload.tar.gz"
    packed = io.BytesIO()
    with tarfile.open(payload) as old, tarfile.open(fileobj=packed, mode="w") as new:
        for member in old:
            data = old.extractfile(member).read() if member.isfile() else None
            if member.name.endswith("adapter/main.py"):
                before = f'"id": "{NAME}", "version": 1'.encode()
                if data.count(before) != 1:
                    raise SystemExit("the adapter no longer states its version where this script looks for it")
                data = data.replace(before, before[:-1] + b"2")
                member.size = len(data)
            new.addfile(member, io.BytesIO(data) if data is not None else None)
    payload.write_bytes(gzip.compress(packed.getvalue(), 1))
    manifest = json.loads((target / "extension.json").read_text())
    manifest["version"] = 2
    manifest["files"]["payload.tar.gz"] = hashlib.sha256(payload.read_bytes()).hexdigest()
    (target / "extension.json").write_text(json.dumps(manifest))
    return target


def adapters() -> int:
    """Running processes of the extension, which show who serves the document operations."""
    lines = subprocess.run(["ps", "-axo", "command"], capture_output=True, text=True, check=True).stdout.splitlines()
    return sum(line.split()[0].endswith("/python/bin/python3") and line.endswith("/adapter/main.py") for line in map(str.strip, lines) if line)


class Case:
    def __init__(self, folder: Path, host: Path):
        self.folder, self.host, self.rows = folder, host, []
        self.boot()

    def boot(self) -> None:
        self.process, origin = start(self.host, self.folder / "data", None, self.folder)
        self.client = Client(origin, timeout=180)

    def restart(self) -> None:
        stop(self.process)
        self.boot()

    def call(self, method: str, **params) -> dict:
        return self.client.call(method, **params)

    def register(self, bundle: Path, method: str = "register", digest: str | None = None) -> dict:
        digest = digest or self.call("extension.external.review", dir=str(bundle))["review_digest"]
        return self.call(f"extension.external.{method}", dir=str(bundle), approved_review_digest=digest)

    def state(self) -> dict:
        rows = {row["id"]: row for row in self.call("extension.external.list")["extensions"]}
        return {name: rows.get(NAME, {}).get(name) for name in ("version", "status", "degraded_reason")}

    def check(self, name: str, action) -> None:
        try:
            found, ok = action(), True
        except Exception as error:
            found, ok = f"{type(error).__name__}: {str(error)[:500]}", False
        self.rows.append({"check": name, "passed": ok, "found": found})
        print("通过" if ok else "失败", name, "｜", json.dumps(found, ensure_ascii=False)[:300], flush=True)

    def refused(self, name: str, code: str, action) -> None:
        def attempt():
            try:
                action()
            except Exception as error:
                expect(code in str(error), str(error))
                return str(error)[:300]
            raise AssertionError("没有拒绝")
        self.check(name, attempt)

    def in_state(self, name: str, **wanted) -> None:
        def attempt():
            state = self.state()
            expect(all(state[key] == value for key, value in wanted.items()), state)
            return state
        self.check(name, attempt)

    def serves(self, name: str, by_extension: bool) -> None:
        def attempt():
            result = Trial(self.client).call("sheet_write", document={
                "sheets": [{"name": "Items", "columns": ["Name", "=Code"], "rows": [["A", "001"]]}]})
            expect((adapters() > 0) == by_extension, {"adapters": adapters()})
            return {"served_by": "extension" if by_extension else "sdk", "sha256": result["output"]["sha256"]}
        self.check(name, attempt)


def scenario(case: Case, built: Path, folder: Path) -> None:
    ours, other = key(folder, "ours"), key(folder, "other")
    first, unsigned, foreign, altered = (folder / name for name in ("first", "unsigned", "foreign", "altered"))
    for copy in (first, unsigned, foreign, altered):
        shutil.copytree(built, copy)
        (copy / "extension.sig.json").unlink(missing_ok=True)
    signature = sign(first, ours, "ours")
    sign(foreign, other, "other")
    sign(altered, ours, "ours")
    with (altered / "payload.tar.gz").open("ab") as file:
        file.write(b"\0")
    second = newer(first, folder / "second")
    sign(second, ours, "ours")

    case.call("domain.trust.add", key_id="ours", publisher="Acceptance", public_key=signature["public_key"])
    case.refused("没有签名的包不能登记", "extension_signature_required", lambda: case.register(unsigned))
    case.refused("不受信任的发布者不能登记", "extension_signature_untrusted", lambda: case.register(foreign))
    case.refused("签名后改过内容的包不能登记", "extension_executable_tampered", lambda: case.register(altered))
    case.refused("与审阅摘要不符不能登记", "extension_review_mismatch", lambda: case.register(first, digest="0" * 64))
    case.serves("登记之前由 SDK 执行", False)
    case.check("已签名的包可以登记", lambda: case.register(first)["signature"]["status"])
    case.in_state("登记后处于启用状态", version=1, status="active")
    case.serves("登记之后由扩展执行", True)

    def everything():
        rows = run(case.client)
        failed = [row for row in rows if not (row["accepted"] and row["refused"])]
        expect(not failed, failed)
        return f"{len(rows)} 项操作"
    case.check("启用扩展后全部材料操作的正反例", everything)
    case.refused("新版本不能用登记接口替换", "blocked", lambda: case.register(second))
    case.check("升级到新版本", lambda: case.register(second, "upgrade")["extension"]["version"])
    case.in_state("升级后是新版本", version=2, status="active")
    case.serves("升级后的扩展可以执行", True)
    case.refused("不能降回旧版本", "blocked", lambda: case.register(first, "upgrade"))
    case.restart()
    case.in_state("重启 Host 后仍启用", version=2, status="active")
    case.serves("重启后的扩展可以执行", True)
    case.call("domain.trust.remove", key_id="ours")
    case.in_state("撤销发布者后停用", status="degraded", degraded_reason="extension_signature_untrusted")
    case.serves("撤销后由 SDK 执行", False)
    case.refused("撤销后不能再登记", "extension_signature_untrusted", lambda: case.register(second))
    case.call("domain.trust.add", key_id="ours", publisher="Acceptance", public_key=signature["public_key"])
    case.check("恢复信任后可以重新登记", lambda: case.register(second)["signature"]["status"])
    case.check("可以注销", lambda: case.call("extension.external.unregister", id=NAME))
    case.restart()
    case.in_state("注销在重启后仍然有效", status="disabled")
    case.serves("注销后由 SDK 执行", False)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--bundle", type=Path, required=True)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    if adapters():
        raise SystemExit("另有材料扩展在运行，无法分辨由谁执行")
    with tempfile.TemporaryDirectory(prefix="external-extension-") as temp:
        folder = Path(temp).resolve()
        case = Case(folder, args.host.resolve())
        try:
            scenario(case, args.bundle.resolve(), folder)
        finally:
            stop(case.process)
    if args.out:
        args.out.write_text(json.dumps(case.rows, ensure_ascii=False, indent=2) + "\n")
    failed = [row["check"] for row in case.rows if not row["passed"]]
    print(f"检查 {len(case.rows)}，未通过 {len(failed)} {' '.join(failed)}")
    return int(bool(failed))


if __name__ == "__main__":
    sys.exit(main())
