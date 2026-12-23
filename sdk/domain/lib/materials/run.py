"""L1 process entry. Untrusted requests have no path or command parameters."""

import base64
import json
import os
import resource
import sys
from pathlib import Path

# Only import bundled modules and the installed environment.
os.environ["OPENPYXL_LXML"] = "False"
sys.dont_write_bytecode = True

from documents import OPERATIONS, OPTIONAL, process_document
from inputs import MAX_FILE, Invalid, get_input, inspect, require
from office import read_workbook, recognize, workbook
from report import compile_plan, execute


def process(request, local=False):
    operation = request["operation"]
    if operation == "compile":
        return {"plan_digest": compile_plan(request["plan"]), "runtime": "report/1"}
    require(
        operation
        in (
            *OPERATIONS,
            "ocr_options",
            "inspect",
            "preview",
            "render",
            "recognize",
            "workbook",
            "workbook_read",
        ),
        "未知的文件操作",
    )
    minimum = 0 if operation in (*OPTIONAL, "ocr_options", "workbook") else 1
    require(minimum <= len(request["materials"]) <= 32, "材料数量超出范围")
    materials = []
    total = 0
    for material in request["materials"]:
        name, content = get_input(material, local)
        total += len(content)
        require(total <= MAX_FILE, "材料总量超过 64 MiB")
        materials.append((name, content))
    if operation in OPERATIONS:
        return process_document(operation, materials, request.get("document", {}))
    if operation == "ocr_options":
        require(not materials, "能力查询无需材料")
        from ocr_engines import describe_options

        return describe_options()
    if operation == "recognize":
        options = request.get("document") or {}
        require(isinstance(options, dict), "识别版面选项无效")
        return recognize(
            materials,
            request.get("regions"),
            options.get("form_frame"),
            request.get("batch"),
        )
    if operation == "workbook_read":
        require(len(materials) == 1, "每次读取一个工作簿")
        name, data = materials[0]
        return read_workbook(name, data, request.get("range", {}))
    if operation == "workbook":
        result, data = workbook(request["workbook"])
        result["output_base64"] = base64.b64encode(data).decode()
        return result
    if operation == "inspect":
        return {
            "materials": [
                {"name": name, "sha256": m["sha256"], **inspect(name, data)}
                for (name, data), m in zip(materials, request["materials"], strict=True)
            ]
        }
    result, data = execute(
        request["plan"], request["day"], materials, operation == "render"
    )
    if data is not None:
        if "output" in request:
            require(local, "受管调用不能写入本机路径")
            with Path(request["output"]).open("xb") as f:
                f.write(data)
        else:
            result["output_base64"] = base64.b64encode(data).decode()
    return result


def main():
    try:
        resource.setrlimit(resource.RLIMIT_CPU, (45, 50))
        resource.setrlimit(resource.RLIMIT_FSIZE, (64 * 1024 * 1024, 64 * 1024 * 1024))
        if sys.platform.startswith("linux"):
            resource.setrlimit(resource.RLIMIT_AS, (1024**3, 1024**3))
        body = sys.stdin.buffer.read(96 * 1024 * 1024 + 1)
        require(len(body) <= 96 * 1024 * 1024, "请求过大")
        result = process(json.loads(body), local=sys.argv[1:] == ["--local"])
        print(
            json.dumps(
                {"ok": True, "result": result}, ensure_ascii=False, allow_nan=False
            )
        )
    except Invalid as exc:
        print(json.dumps({"ok": False, "error": exc.details}, ensure_ascii=False))
    except Exception as exc:  # noqa: BLE001 - JSON boundary must not echo uploaded content.
        # Do not forward parser data, filesystem paths or the original request.
        print(
            json.dumps(
                {
                    "ok": False,
                    "error": {
                        "code": "invalid_material",
                        "message": "材料处理未完成：文件内容或参数与此操作不符",
                        "location": type(exc).__name__,
                    },
                },
                ensure_ascii=False,
            )
        )


if __name__ == "__main__":
    main()
