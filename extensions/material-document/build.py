#!/usr/bin/env python3
"""Builds the `material.document` extension bundle, with its own Python runtime.

    build.py --runtime <relocatable CPython> --output <dir> [--wheelhouse <dir>]
             [--poppler-bin <dir>] [--tesseract-bin <dir>] [--tessdata <dir>]

The bundle is `extension.json`, `bin/main.sh` and one `payload.tar.gz` holding the interpreter,
the hash-locked third-party packages, the SDK's material runner, poppler's command-line tools
and Tesseract with the libraries they load and its language data (`native/`, see native.py)
and the adapter. The manifest pins the
payload by digest, so signing the manifest signs everything that will run. Sign the result with
`sign.mjs`. The interpreter must be relocatable (for example a python-build-standalone
`install_only` tree); it, poppler and Tesseract must match the platform the bundle is for.
"""

import argparse
import base64
import gzip
import hashlib
import json
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

import native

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


def prune_pillow_image_math(site: Path) -> None:
    # The document runner does not use ImageMath. Remove both the wrapper and
    # the native module from shipped runtimes while the fixed wheel is pending.
    pillow = site / "PIL"
    (pillow / "ImageMath.py").unlink(missing_ok=True)
    for binary in pillow.glob("_imagingmath.*"):
        binary.unlink()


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


def sample_pdf(text: str = "devdesk smoke") -> bytes:
    """A one-page PDF that says `text` in Helvetica (a standard font, not embedded)."""
    content = b"BT /F1 24 Tf 72 700 Td (%s) Tj ET" % text.encode("ascii")
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] "
        b"/Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>",
        b"<< /Length %d >>\nstream\n%s\nendstream" % (len(content), content),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    ]
    out, offsets = bytearray(b"%PDF-1.4\n"), []
    for number, body in enumerate(objects, 1):
        offsets.append(len(out))
        out += b"%d 0 obj\n%s\nendobj\n" % (number, body)
    xref = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objects) + 1)
    out += b"".join(b"%010d 00000 n \n" % offset for offset in offsets)
    out += b"trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (len(objects) + 1, xref)
    return bytes(out)


def pinned(name: str, data: bytes) -> dict:
    return {"name": name, "sha256": sha256(data),
            "content_base64": base64.b64encode(data).decode("ascii")}


def smoke(runtime_copy: Path, payload_root: Path) -> None:
    """The packed interpreter must run the runner, every PDF tool of the packed poppler and the
    packed Tesseract before anything is shipped. The environment is the adapter's (main.py): only
    the bundle and the system on the search path, fontconfig pointed at the system fonts, the
    packed language data, a private TMPDIR."""
    with tempfile.TemporaryDirectory() as scratch:
        fonts = Path(scratch) / "fonts.conf"
        dirs = "/System/Library/Fonts" if sys.platform == "darwin" else "/usr/share/fonts"
        fonts.write_text(f"<fontconfig><dir>{dirs}</dir><cachedir>{scratch}/font-cache</cachedir>"
                         "</fontconfig>\n")
        env = {"PATH": f"{payload_root / 'native/bin'}:/usr/bin:/bin", "LANG": "en_US.UTF-8",
               "FONTCONFIG_FILE": str(fonts), "TMPDIR": scratch, "HOME": scratch,
               "TESSDATA_PREFIX": str(payload_root / "native/share/tessdata")}
        if sys.platform.startswith("linux"):
            env["LD_LIBRARY_PATH"] = str(payload_root / "native/lib")

        subprocess.run(
            [str(python_of(runtime_copy)), "-I", "-B", "-c",
             "from importlib.util import find_spec; "
             "assert find_spec('PIL.ImageMath') is None and find_spec('PIL._imagingmath') is None"],
            env=env, check=True, timeout=10,
        )

        def run(request: dict) -> dict:
            done = subprocess.run(
                [str(python_of(runtime_copy)), "-E", "-B", "-s",
                 str(payload_root / "sdk/lib/materials/run.py")],
                input=json.dumps(request).encode(), cwd=payload_root / "sdk", env=env,
                capture_output=True, timeout=60,
            )
            reply = json.loads(done.stdout or b"{}")
            if reply.get("ok") is not True:
                sys.exit(f"the packed runtime cannot run {request['operation']}: "
                         f"{reply.get('error')} {done.stderr.decode()[-400:]}")
            return reply["result"]

        text, blank = pinned("text.pdf", sample_pdf()), pinned("blank.pdf", sample_pdf(""))
        capabilities = run({"operation": "document_capabilities", "materials": []})
        if not all(capabilities["pdf"].values()):
            sys.exit(f"the packed poppler is incomplete: {capabilities['pdf']}")
        read = run({"operation": "pdf_read", "materials": [text]})
        if "devdesk smoke" not in read["pages"][0]["text"]:
            sys.exit(f"the packed poppler read the wrong text: {read['pages'][0]}")
        merged = run({"operation": "pdf_merge", "materials": [text, blank]})
        if merged["page_count"] != 2:
            sys.exit(f"the packed poppler merged the wrong pages: {merged['page_count']}")
        # A page whose font could not be found renders as blank as an empty page.
        pages = [run({"operation": "pdf_render", "materials": [pdf],
                      "document": {"resolution": 1000}})["output_base64"] for pdf in (text, blank)]
        if len(pages[0]) < len(pages[1]) + 1024:
            sizes = [len(page) for page in pages]
            sys.exit(f"the packed poppler rendered no text (PNG sizes {sizes}): check fontconfig")
        # Inspecting an image runs OCR: the packed Tesseract must read the rendered page.
        image = pinned("page.png", base64.b64decode(pages[0]))
        scan = run({"operation": "inspect", "materials": [image]})["materials"][0]
        if "devdesk" not in [word["text"].lower() for word in scan["words"]]:
            sys.exit(f"the packed Tesseract did not read the page: {scan}")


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
    parser.add_argument("--poppler-bin", type=Path,
                        help="directory holding pdfinfo, pdftotext, pdftoppm and pdfunite; "
                             "default: the ones on PATH")
    parser.add_argument("--tesseract-bin", type=Path,
                        help="directory holding tesseract; default: the one on PATH")
    parser.add_argument("--tessdata", type=Path,
                        help="directory holding eng.traineddata (and chi_sim.traineddata to read "
                             "Chinese); default: the one tesseract reads")
    args = parser.parse_args()
    if args.output.exists() and any(args.output.iterdir()):
        sys.exit(f"{args.output} is not empty")
    tools = {
        **native.locate(native.POPPLER, args.poppler_bin, "install poppler or pass --poppler-bin"),
        **native.locate(native.TESSERACT, args.tesseract_bin,
                        "install tesseract or pass --tesseract-bin"),
    }
    languages = native.tessdata(tools["tesseract"], args.tessdata)
    with tempfile.TemporaryDirectory() as scratch:
        work = Path(scratch)
        payload = work / "payload"
        shutil.copytree(args.runtime, payload / "python", symlinks=True)
        install_packages(payload / "python", args.wheelhouse, work)
        prune_pillow_image_math(next((payload / "python").glob("lib/python3*/site-packages")))
        prune(payload / "python")
        native.bundle(tools, languages, payload / "native")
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
