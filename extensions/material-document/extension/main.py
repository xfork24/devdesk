"""Document operations as a DevDesk L1 extension (`material.document/1`).

The Host owns policy: who may call, which pinned materials, replay and receipts, and what a
result must prove. This process only computes. It is handed material references, reads the
files through `host.material.read`, runs the SDK's material runner on them, and writes any
produced file with `host.material.put`. It never sees a path outside its own directory.
"""

import base64
import hashlib
import json
import os
import subprocess
import sys
import uuid
from pathlib import Path

HOME = Path(__file__).resolve().parent.parent
ROOT = HOME / "sdk"
# poppler's tools, Tesseract and the libraries they load, packed by build.py (see native.py).
NATIVE = HOME / "native"
# fontconfig reads its configuration from the build machine's prefix, which the sandbox hides;
# this one points it at the system fonts (the sandbox may read them) and a private cache.
FONT_DIRS = {"darwin": ["/System/Library/Fonts"], "linux": ["/usr/share/fonts"]}
READERS = [
    "inspect", "image_info", "pdf_read", "word_read", "sheet_read",
    "workbook_read", "document_capabilities", "layout", "extract",
]
PRODUCERS = ["workbook", "pdf_merge", "pdf_render", "image_transform", "word_write", "sheet_write"]
HANDLERS = [f"material.document.{name}" for name in (*READERS, *PRODUCERS)]
CHUNK = 1024 * 1024
RUN_TIMEOUT = 90
MAX_RESPONSE = 96 * 1024 * 1024
# A tool or engine that is missing or silent says nothing about the material. The Host reports
# both runner codes as this one (`run` in crates/host/src/transport/material_processor.rs).
DEPENDENCY_UNAVAILABLE = "dependency_unavailable"
DEPENDENCY_CODES = {DEPENDENCY_UNAVAILABLE, "missing_dependency"}

_stdin = sys.stdin.buffer
_counter = 0


def send(message):
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", **message}, separators=(",", ":")) + "\n")
    sys.stdout.flush()


def host(method, params):
    """A callback into the Host; the Host sends nothing else while a call is running."""
    global _counter
    _counter += 1
    call = f"h{_counter}"
    send({"id": call, "method": method, "params": params})
    while True:
        line = _stdin.readline()
        if not line:
            raise RuntimeError("the Host closed the connection")
        message = json.loads(line)
        if "method" not in message and message.get("id") == call:
            if "error" in message:
                data = message["error"].get("data") or {}
                raise Failure(data.get("code", "extension_failed"), message["error"]["message"])
            return message["result"]


class Failure(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code


def read_material(reference):
    parts, offset = [], 0
    while True:
        reply = host(
            "host.material.read",
            {"material_id": reference["material_id"], "sha256": reference["sha256"], "offset": offset},
        )
        chunk = base64.b64decode(reply["content_base64"])
        parts.append(chunk)
        offset += len(chunk)
        if reply["eof"]:
            break
    data = b"".join(parts)
    if hashlib.sha256(data).hexdigest() != reference["sha256"]:
        raise Failure("invalid_material", "材料摘要与引用不符")
    return data


def put_material(name, data):
    upload = uuid.uuid4().hex
    offset = 0
    while True:
        chunk = data[offset:offset + CHUNK]
        last = offset + len(chunk) >= len(data)
        reply = host(
            "host.material.put",
            {
                "upload_id": upload, "name": name, "purpose": "result", "offset": offset,
                "content_base64": base64.b64encode(chunk).decode("ascii"), "last": last,
            },
        )
        offset += len(chunk)
        if last:
            return reply["material"]


def font_config():
    """Writes the fontconfig file once per process and returns its path."""
    path = HOME / "fonts.conf"
    if not path.exists():
        platform = "darwin" if sys.platform == "darwin" else "linux"
        dirs = "".join(f"<dir>{d}</dir>" for d in FONT_DIRS[platform])
        path.write_text(
            '<?xml version="1.0"?><!DOCTYPE fontconfig SYSTEM "fonts.dtd">'
            f"<fontconfig>{dirs}<cachedir>{HOME / 'font-cache'}</cachedir></fontconfig>\n"
        )
    return path


def runner_env():
    """The packed tools come first; the system's follow, as in the Host's own SDK path."""
    env = {
        "PATH": f"{NATIVE / 'bin'}:{os.environ.get('PATH', '')}",
        "LANG": "en_US.UTF-8",
        "FONTCONFIG_FILE": str(font_config()),
        # Tesseract's language data packed with it; its compiled-in path is the build machine's.
        "TESSDATA_PREFIX": str(NATIVE / "share" / "tessdata"),
        # The private scratch directory: the only place outside the bundle the sandbox lets
        # this process write, and where the runner's temporary files must go.
        "TMPDIR": os.environ.get("TMPDIR", str(HOME)),
        "HOME": os.environ.get("HOME", str(HOME)),
    }
    if sys.platform.startswith("linux"):
        env["LD_LIBRARY_PATH"] = str(NATIVE / "lib")
    return env


def run_runner(request):
    """The same managed runner the Host's own SDK path uses."""
    needs_v4 = request["operation"] in ("layout", "extract") or "calibration" in request
    script = ROOT / "lib" / "materials" / ("run_v4.py" if needs_v4 else "run.py")
    done = subprocess.run(
        [sys.executable, "-E", "-B", "-s", str(script)],
        input=json.dumps(request).encode(),
        cwd=ROOT,
        env=runner_env(),
        capture_output=True,
        timeout=RUN_TIMEOUT,
    )
    if len(done.stdout) > MAX_RESPONSE:
        raise Failure("invalid_response", "材料处理器响应过大")
    try:
        value = json.loads(done.stdout)
    except ValueError:
        raise Failure("invalid_response", "材料处理器响应格式错误") from None
    if value.get("ok") is not True:
        error = value.get("error") or {}
        code = DEPENDENCY_UNAVAILABLE if error.get("code") in DEPENDENCY_CODES else "invalid_params"
        raise Failure(code, error.get("message") or "材料处理失败")
    if not isinstance(value.get("result"), dict):
        raise Failure("invalid_response", "材料处理器没有返回结果")
    return value["result"]


def execute(handler, arguments):
    operation = handler.removeprefix("material.document.")
    if operation not in (*READERS, *PRODUCERS) or arguments.get("operation") != operation:
        raise Failure("invalid_params", "处理器与操作不一致")
    request = dict(arguments)
    request["materials"] = [
        {
            "name": reference["name"],
            "sha256": reference["sha256"],
            "content_base64": base64.b64encode(read_material(reference)).decode("ascii"),
        }
        for reference in arguments.get("materials", [])
    ]
    result = run_runner(request)
    if operation == "document_capabilities":
        # The runner reports what is installed; the report generations come with this bundle.
        result["material_version"] = 4
        result["report_versions"] = [1, 2]
        if isinstance(result.get("operations"), list):
            result["operations"].extend(["layout", "extract"])
    encoded = result.pop("output_base64", None)
    if operation in PRODUCERS:
        if encoded is None:
            raise Failure("invalid_response", "处理器未返回文档")
        result["output"] = put_material(arguments["filename"], base64.b64decode(encoded))
    elif encoded is not None:
        raise Failure("invalid_response", "只读操作不应返回文档")
    return result


def main():
    for line in _stdin:
        if not line.strip():
            continue
        message = json.loads(line)
        call, method, params = message.get("id"), message.get("method"), message.get("params") or {}
        if method == "extension.describe":
            send({"id": call, "result": {"id": "material.document", "version": 1,
                                         "handlers": HANDLERS, "rpc_methods": []}})
        elif method == "extension.prepare_tool":
            send({"id": call, "result": {"plan": params.get("arguments", {})}})
        elif method == "extension.execute_tool":
            try:
                output = execute(params["handler"], params["arguments"])
                send({"id": call, "result": {"status": "completed", "output": output}})
            except Failure as failure:
                send({"id": call, "result": {"status": "failed", "code": failure.code, "message": str(failure)}})
            except subprocess.TimeoutExpired:
                send({"id": call, "result": {"status": "failed", "code": "extension_timeout",
                                             "message": "材料处理超时"}})
        else:
            send({"id": call, "error": {"code": -32601, "message": f"unknown method {method}",
                                        "data": {"code": "method_not_found"}}})


if __name__ == "__main__":
    main()
