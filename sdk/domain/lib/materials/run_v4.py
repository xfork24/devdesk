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

from inputs import MAX_FILE, Invalid, get_input, require
from run import process as legacy


def process(request, local=False):
    operation = request["operation"]
    if operation == "calibrate":
        require(local, "校准训练仅支持离线运行")
        from calibration import evaluate

        return evaluate(request)
    if operation == "recognize":
        from calibration import apply_scores, prepare
        from ocr_engines import _CONTEXT

        selection = request["calibration"]
        tables = prepare(
            _CONTEXT.get("calibration"),
            selection,
            request.get("regions", [{"key": "image"}]),
        )
        return apply_scores(legacy(request, local), selection, tables)
    if operation in ("layout", "extract"):
        require(len(request["materials"]) == 1, "每次处理一个原件")
        material = get_input(request["materials"][0], local)
        spec = request["document"]
        evidence = request.get("_evidence", {})
        if "ocr" in evidence:
            require(
                evidence["ocr"]["sha256"] == request["materials"][0]["sha256"],
                "识别原件不符",
            )
        if operation == "layout":
            from layout import layout

            result = layout(material, spec, evidence.get("ocr"))
            if "ocr_command" in spec:
                result["ocr_command"] = spec["ocr_command"]
            return result
        from extract import extract

        return extract(material, spec, evidence)
    from report_v2 import compile_plan, execute

    if operation == "compile":
        return {"plan_digest": compile_plan(request["plan"]), "runtime": "report/2"}
    require(
        operation in ("preview", "render") and 1 <= len(request["materials"]) <= 8,
        "不支持的报表操作或输入数量",
    )
    materials = []
    total = 0
    for item in request["materials"]:
        material = get_input(item, local)
        total += len(material[1])
        require(total <= MAX_FILE, "材料总量超过 64 MiB")
        materials.append(material)
    result, data = execute(
        request["plan"],
        request["day"],
        materials,
        operation == "render",
        request.get("expected_projection"),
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
