"""Rebuild a local report revision, compare every payload, sign once for both Hosts."""

import argparse
import hashlib
import json
import os
import subprocess
import tempfile
from pathlib import Path
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[2]


def sha(data):
    return hashlib.sha256(data).hexdigest()


def payload(path):
    with ZipFile(path) as package:
        names = package.namelist()
        assert len(names) == len(set(names))
        return {k: sha(package.read(k)) for k in names if k != "domain.sig.json"}


def widen_area(root):
    """Local experiment only. Adjust the single known crop and its test expectations."""
    service = root / "services/daily-report"
    for path in [
        root / "domain.json",
        service / "src/regions.mjs",
        service / "fixtures/empty-recognition.json",
        *(service / "tests" / f"{test}.test.mjs" for test in ("logic", "assembly", "flow")),
    ]:
        lines = path.read_text().splitlines(keepends=True)
        edits = 0
        for index, line in enumerate(lines):
            if "0.134" in line and "0.3," in line and "0.19" in line:
                lines[index] = line.replace("0.19", "0.23")
                edits += 1
            if '"1.0.1"' in line:
                lines[index] = line.replace('"1.0.1"', '"1.0.2"')
                edits += 1
        assert edits == (2 if path.stem in ("logic.test", "assembly.test") else 1), path
        path.write_text("".join(lines))
    return sha(subprocess.check_output(["git", "diff"], cwd=root))


def run(args):
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp) / "source"
        subprocess.run(
            ["git", "clone", "-q", "--no-local", args.source.resolve(), root],
            check=True,
        )
        subprocess.run(
            ["git", "checkout", "-q", "--detach", args.revision], cwd=root, check=True
        )
        assert (
            subprocess.check_output(
                ["git", "rev-parse", "HEAD"], cwd=root, text=True
            ).strip()
            == args.revision
        )
        assert not subprocess.check_output(["git", "status", "--porcelain"], cwd=root)
        env = os.environ.copy()
        env.pop("DEVDESK_SDK", None)
        if args.sdk:
            env["DEVDESK_SDK"] = str(args.sdk.resolve())
        with (out / "build.log").open("w") as log:
            subprocess.run(
                ["./build.sh"],
                cwd=root,
                env=env,
                stdout=log,
                stderr=subprocess.STDOUT,
                check=True,
            )
        (original,) = (root / "dist").glob("*.zip")
        files, reference = payload(original), payload(args.reference)
        diff = sorted(
            k
            for k in files.keys() | reference.keys()
            if files.get(k) != reference.get(k)
        )
        assert not diff, diff
        baseline = sha(original.read_bytes())
        change = None
        if args.widen_area:
            change = widen_area(root)
            original.unlink()
            with (out / "variant.log").open("w") as log:
                for action in ("test", "build"):
                    subprocess.run(
                        ["./build.sh", action],
                        cwd=root,
                        env=env,
                        stdout=log,
                        stderr=subprocess.STDOUT,
                        check=True,
                    )
            (original,) = (root / "dist").glob("*.zip")
            files = payload(original)
        signed = out / "signed.zip"
        script = """
        import {generateKeyPair, signZip} from "./sdk/domain/lib/sign.mjs";
        import fs from "node:fs";
        const keys = generateKeyPair();
        const signer = {privateKeyPem:keys.privateKeyPem, keyId:"fixture", publisher:"isolated"};
        fs.writeFileSync(process.argv[2], signZip(fs.readFileSync(process.argv[1]),signer).archive);
        console.log(keys.publicKeyBase64);
        """
        key = subprocess.check_output(
            ["node", "--input-type=module", "-e", script, original, signed],
            cwd=ROOT,
            text=True,
        ).strip()
        assert payload(signed) == files
        trust = dict(key_id="fixture", publisher="isolated", public_key=key, added_at=1)
        record = dict(
            source=args.revision,
            sdk="explicit" if args.sdk else "bundled",
            bundled_sdk=sha((root / ".devdesk/ci/sdk.tar.gz").read_bytes()),
            reference=sha(args.reference.read_bytes()),
            baseline=baseline,
            patch=change,
            changed=sorted(
                k
                for k in files.keys() | reference.keys()
                if files.get(k) != reference.get(k)
            ),
            built=sha(original.read_bytes()),
            signed=sha(signed.read_bytes()),
            trust=trust,
            files=files,
        )
        (out / "candidate.json").write_text(
            json.dumps(record, indent=2, sort_keys=True) + "\n"
        )
        print(record["signed"], len(files))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--source",
        type=Path,
        default=os.environ.get("DEVDESK_REPORT_SOURCE"),
        required=not os.environ.get("DEVDESK_REPORT_SOURCE"),
    )
    parser.add_argument("--revision", required=True)
    parser.add_argument("--reference", type=Path, required=True)
    parser.add_argument("--sdk", type=Path)
    parser.add_argument("--widen-area", action="store_true")
    parser.add_argument("--out", type=Path, required=True)
    run(parser.parse_args())
