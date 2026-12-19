#!/usr/bin/env python3
"""Builds the `material.document` extension bundle, with its own Python runtime.

    build.py --runtime <relocatable CPython> --output <dir> [--wheelhouse <dir>]

The bundle is `extension.json`, `bin/main.sh` and one `payload.tar.gz` holding the interpreter,
the hash-locked third-party packages, the SDK's material runner and the adapter. The manifest
pins the payload by digest, so signing the manifest signs everything that will run. Sign the
result with `sign.mjs`. The interpreter must be relocatable (for example a python-build-standalone
`install_only` tree) and its platform decides the platform of the bundle.
"""

import argparse
import gzip
import hashlib
import json
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
LOCKS = [REPO / "sdk/domain/lib/materials/requirements.txt", REPO / "scripts/check/requirements.txt"]
READERS = [
    "inspect", "image_info", "pdf_read", "word_read", "sheet_read",
    "workbook_read", "document_capabilities", "layout", "extract",
]
PRODUCERS = ["workbook", "pdf_merge", "pdf_render", "image_transform", "word_write", "sheet_write"]
# Not needed to run documents; removing them keeps the payload small.
PRUNE = [
    "test", "tests", "idlelib", "tkinter", "turtledemo", "ensurepip", "lib2to3", "__pycache__",
    "turtle.py", "pydoc_data", "distutils",
]
PRUNE_PACKAGES = ["pip", "setuptools", "pkg_resources", "_distutils_hack", "wheel"]
HANDLER_TIMEOUT = 120
# Each process unpacks its own copy of the runtime (about 90 MiB) and runs one document at a time.
CONCURRENCY = 4


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def python_of(runtime: Path) -> Path:
    for name in ("bin/python3", "bin/python"):
        if (runtime / name).is_file():
            return runtime / name
    sys.exit(f"{runtime} has no bin/python3: pass a relocatable CPython tree")


def prune(root: Path) -> None:
    for path in sorted(root.rglob("*"), key=lambda p: -len(p.parts)):
        if path.name in PRUNE and (path.is_dir() or path.is_file()):
            shutil.rmtree(path) if path.is_dir() else path.unlink()
    for site in root.glob("lib/python3*/site-packages"):
        for name in PRUNE_PACKAGES:
            for path in (*site.glob(name), *site.glob(f"{name}-*")):
                shutil.rmtree(path) if path.is_dir() else path.unlink()
    for path in (*root.glob("bin/pip*"), *root.glob("bin/idle*"), *root.glob("bin/pydoc*")):
        path.unlink()
    shutil.rmtree(root / "share", ignore_errors=True)
    shutil.rmtree(root / "include", ignore_errors=True)


def install_packages(runtime_copy: Path, wheelhouse: Path | None, work: Path) -> None:
    lock = work / "requirements.txt"
    # The SDK's lock includes the runner's lock by relative path; both are read here directly.
    lines = [line for path in LOCKS for line in path.read_text().splitlines()
             if not line.startswith("-r ")]
    lock.write_text("\n".join(lines) + "\n")
    site = next(runtime_copy.glob("lib/python3*/site-packages"))
    command = [
        str(python_of(runtime_copy)), "-m", "pip", "install", "--no-deps", "--require-hashes",
        "--only-binary=:all:", "--disable-pip-version-check", "--target", str(site),
        "-r", str(lock),
    ]
    if wheelhouse:
        command += ["--no-index", "--find-links", str(wheelhouse)]
    subprocess.run(command, check=True)


def smoke(runtime_copy: Path, payload_root: Path) -> None:
    """The packed interpreter must run the runner before anything is shipped."""
    request = json.dumps({"operation": "document_capabilities", "materials": []})
    done = subprocess.run(
        [str(python_of(runtime_copy)), "-E", "-B", "-s",
         str(payload_root / "sdk/lib/materials/run.py")],
        input=request.encode(), cwd=payload_root / "sdk", capture_output=True, timeout=60,
    )
    reply = json.loads(done.stdout or b"{}")
    if reply.get("ok") is not True:
        sys.exit(f"the packed runtime cannot run the material runner: {done.stderr.decode()[-400:]}")


def archive(root: Path, target: Path) -> None:
    """A reproducible gzip tar: sorted entries, fixed owner and time."""
    entries = sorted(root.rglob("*"), key=lambda p: p.relative_to(root).as_posix())
    with open(target, "wb") as raw, gzip.GzipFile(fileobj=raw, mode="wb", mtime=0, compresslevel=9) as gz:
        with tarfile.open(fileobj=gz, mode="w", format=tarfile.PAX_FORMAT) as tar:
            for path in entries:
                info = tar.gettarinfo(str(path), arcname=path.relative_to(root).as_posix())
                info.uid = info.gid = 0
                info.uname = info.gname = ""
                info.mtime = 0
                if path.is_file() and not path.is_symlink():
                    with open(path, "rb") as handle:
                        tar.addfile(info, handle)
                else:
                    tar.addfile(info)


def manifest(executable_sha: str, payload_sha: str) -> dict:
    handlers = [{"name": f"material.document.{name}", "read_only": True, "timeout_secs": HANDLER_TIMEOUT}
                for name in READERS]
    handlers += [{"name": f"material.document.{name}", "writes_materials": True,
                  "timeout_secs": HANDLER_TIMEOUT} for name in PRODUCERS]
    return {
        "format": 1, "id": "material.document", "version": 1, "privileged": False,
        "executable": "bin/main.sh", "executable_sha256": executable_sha,
        "sandbox_profile": "restricted", "handlers": handlers, "concurrency": CONCURRENCY,
        "files": {"payload.tar.gz": payload_sha},
    }


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--runtime", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--wheelhouse", type=Path)
    args = parser.parse_args()
    if args.output.exists() and any(args.output.iterdir()):
        sys.exit(f"{args.output} is not empty")
    with tempfile.TemporaryDirectory() as scratch:
        work = Path(scratch)
        payload = work / "payload"
        shutil.copytree(args.runtime, payload / "python", symlinks=True)
        install_packages(payload / "python", args.wheelhouse, work)
        prune(payload / "python")
        shutil.copytree(
            REPO / "sdk/domain/lib/materials", payload / "sdk/lib/materials",
            ignore=shutil.ignore_patterns("__pycache__", "*.pyc", "*.swift", "trial*", "*trial.py", "*.mjs"),
        )
        (payload / "adapter").mkdir()
        shutil.copy(HERE / "extension/main.py", payload / "adapter/main.py")
        smoke(payload / "python", payload)
        (args.output / "bin").mkdir(parents=True, exist_ok=True)
        archive(payload, args.output / "payload.tar.gz")
    launcher = (HERE / "extension/main.sh").read_bytes()
    (args.output / "bin/main.sh").write_bytes(launcher)
    (args.output / "bin/main.sh").chmod(0o755)
    document = manifest(sha256(launcher), sha256((args.output / "payload.tar.gz").read_bytes()))
    (args.output / "extension.json").write_text(json.dumps(document, indent=2) + "\n")
    size = (args.output / "payload.tar.gz").stat().st_size
    print(f"built {args.output} (payload {size / 1048576:.1f} MiB); sign it with sign.mjs")


if __name__ == "__main__":
    main()
