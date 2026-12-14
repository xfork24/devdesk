"""Run a compiled report in a disposable loopback Host with a fresh credential."""

import base64
import http.cookiejar
import json
import os
import re
import secrets
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
from contextlib import contextmanager
from pathlib import Path
from uuid import uuid4

sys.dont_write_bytecode = True
from inputs import Invalid, digest, get_input, require
from report import compile_plan
from verify import compare_expected, verify

SDK = Path(__file__).resolve().parents[2]


class Client:
    def __init__(self, origin, token, timeout=15):
        self.origin = origin
        self.timeout = timeout
        self.opener = urllib.request.build_opener(
            urllib.request.ProxyHandler({}),
            urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()),
        )
        self.post("/session", {"access_token": token})

    def post(self, path, payload):
        raw = isinstance(payload, bytes)
        request = urllib.request.Request(
            self.origin + path,
            data=payload if raw else json.dumps(payload).encode(),
            headers={
                "content-type": "application/octet-stream"
                if raw
                else "application/json"
            },
        )
        try:
            with self.opener.open(request, timeout=self.timeout) as response:
                return response.read()
        except urllib.error.HTTPError as error:
            raise Invalid(
                "试装 HTTP 调用失败", path.split("?")[0], "trial_transport"
            ) from error

    def call(self, method, **params):
        body = json.loads(
            self.post(
                "/rpc", {"method": method, "params": params, "jsonrpc": "2.0", "id": 1}
            )
        )
        if "error" in body:
            error = body["error"]
            raise Invalid(
                error["message"][:1000],
                method,
                error.get("data", {}).get("code", "trial_failed"),
            )
        return body["result"]

    def upload(self, scope, material, purpose):
        name, content = get_input(material)
        attempt = self.call(
            "material.begin",
            **scope,
            command_id=uuid4().hex,
            purpose=purpose,
            name=name,
            size=len(content),
            sha256=digest(content),
        )
        upload_id = attempt["upload_id"]
        offset = attempt["offset"]
        while offset < len(content):
            part = content[offset : offset + attempt["chunk_size"]]
            query = urllib.parse.urlencode(
                {
                    **scope,
                    "upload_id": upload_id,
                    "offset": offset,
                    "sha256": digest(part),
                }
            )
            response = json.loads(self.post("/materials/chunk?" + query, part))
            require(response["offset"] == offset + len(part), "分块回执错误", name)
            offset = response["offset"]
        return self.call("material.commit", **scope, upload_id=upload_id)


@contextmanager
def isolated_host(binary):
    require(binary.is_absolute() and binary.is_file(), "需要已安装的 Host 可执行文件")
    with tempfile.TemporaryDirectory(prefix="devdesk-trial-") as directory:
        root = Path(directory)
        token = secrets.token_hex(32)
        env = {
            "PATH": os.environ.get("PATH", os.defpath),
            "LANG": "en_US.UTF-8",
            "HOME": directory,
            "TMPDIR": directory,
            "DEVDESK_ACCESS_TOKEN": token,
            "DEVDESK_SDK": str(SDK),
            "DEVDESK_PYTHON": sys.executable,
        }
        log = root / "host.log"
        with log.open("w") as output:
            host = subprocess.Popen(
                [
                    str(binary),
                    "--host",
                    "127.0.0.1",
                    "--port",
                    "0",
                    "--data",
                    str(root / "data"),
                ],
                env=env,
                cwd=root,
                stdin=subprocess.DEVNULL,
                stdout=output,
                stderr=output,
            )
            try:
                deadline = time.monotonic() + 20
                while host.poll() is None and time.monotonic() < deadline:
                    bound = re.search(r"http://127\.0\.0\.1:[1-9]\d*", log.read_text())
                    if bound:
                        yield Client(bound[0], token)
                        return
                    time.sleep(0.1)
                raise Invalid("隔离 Host 启动失败", code="trial_unavailable")
            finally:
                host.terminate()
                try:
                    host.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    host.kill()
                    host.wait()


def trial(client, request):
    plan = request["plan"]
    plan_digest = compile_plan(plan)
    day = request["day"]
    info = plan["domain"]
    prefix = info["id"]
    suffix = str(info["revision"])
    target = Path(request["archive"])
    require(
        target.is_absolute()
        and target.is_file()
        and target.stat().st_size <= 2 * 1024 * 1024,
        "试装归档缺失或超过上限",
    )
    archive = target.read_bytes()
    if "manifest" in request:
        manifest = request["manifest"]
        require(
            manifest["archive_sha256"] == digest(archive)
            and manifest["plan_digest"] == plan_digest
            and manifest["domain"] == info,
            "构建清单与归档或业务规则不符",
            code="trial_drift",
        )
        for name in [
            "inputs.py",
            "run.py",
            "report.py",
            "verify.py",
            "trial.py",
            "requirements.txt",
            "plan.schema.json",
        ]:
            require(
                manifest["runtime_files"].get(name)
                == digest(Path(__file__).with_name(name).read_bytes()),
                "运行依赖与已构建版本不符",
                name,
                "trial_drift",
            )
    blob = base64.b64encode(archive).decode()
    if request.get("trust"):
        client.call("domain.trust.add", **request["trust"])
    review = client.call("domain.review", archive=blob)
    installed = client.call(
        "domain.install", archive=blob, approved_review_digest=review["review_digest"]
    )
    before = client.call("query.domain.active")
    epoch = client.call(
        "domain.activate", digest=installed["digest"], epoch=before["epoch"]
    )["epoch"]
    defaults = client.call("query.domain.active")["defaults"]
    require(
        defaults.get("workflow_ref") == f"{prefix}.generate:{suffix}"
        and defaults.get("standard_ref") == f"{prefix}.standard:{suffix}"
        and defaults.get("orchestration", {}).get("mode") == "rust",
        "试装目标与已确认固定流程不符",
    )
    project = client.call(
        "domain.project.create", epoch=epoch, title="Trial", command_id=uuid4().hex
    )["id"]
    scope = {"project_id": project, "domain_epoch": epoch}
    current = client.call("query.workspace", **scope)["active_project"]
    configuration = {
        "standard_ref": defaults["standard_ref"],
        "workflow_ref": defaults["workflow_ref"],
        "orchestration": defaults["orchestration"],
        "role_agent_bindings": defaults.get("role_agent_bindings", {}),
    }
    client.call(
        "project.configuration.update",
        **scope,
        target=project,
        command_id=uuid4().hex,
        expected_revision=current["revision"],
        payload=configuration,
    )
    require(len(request["materials"]) in (2, 3), "试装需两份材料及可选模板")
    refs = [
        client.upload(scope, item, "input" if i < 2 else "template")
        for i, item in enumerate(request["materials"])
    ]
    owner = {"epoch": epoch, "project_id": project, "entity_id": str(uuid4())}
    entity = client.call(
        "domain.entity.put",
        **owner,
        expected_revision=0,
        type_ref=f"{prefix}.batch:{suffix}",
        command_id=uuid4().hex,
        data={"materials": refs, "revision": 1, "day": day},
    )
    config = client.call(
        "query.work_configuration", **scope, owner_id=entity["id"], view="start"
    )["configuration"]
    require(
        config
        and config["data"]["workflow_ref"] == defaults["workflow_ref"]
        and config["data"]["standard_ref"] == defaults["standard_ref"],
        "试装项目未采用目标规范",
    )
    receipt = client.call(
        "domain.workflow.start",
        **owner,
        expected_revision=entity["revision"],
        command_id=uuid4().hex,
        work_configuration_ref=config["id"],
    )
    root = receipt["execution_id"]
    deadline = time.monotonic() + 35
    while True:
        view = client.call(
            "query.domain.workflow", epoch=epoch, project_id=project, execution_id=root
        )
        instance = view["record"]["data"]
        if instance["status"] == "completed":
            break
        for step in view.get("runtime", {}).get("steps", []):
            if step["status"] in (
                "waiting_input",
                "failed",
                "needs_input",
                "cancelled",
                "needs_reconciliation",
            ):
                raise Invalid(
                    step.get("reason") or "试装步骤未通过", step["step"], "trial_failed"
                )
        require(
            instance["status"] not in ("cancelled", "failed", "blocked")
            and time.monotonic() < deadline,
            "试装未按时完成",
            root,
            "trial_failed",
        )
        time.sleep(0.15)
    require(instance["workflow_ref"] == defaults["workflow_ref"], "实际启动版本不符")
    submissions = client.call(
        "query.domain.entities",
        project_id=project,
        epoch=epoch,
        types=[f"{prefix}.workbook:{suffix}"],
    )["records"]
    require(
        len(submissions) == 1 and submissions[0]["origin"]["root_id"] == root,
        "缺少原工作流制表结果",
    )
    entity = submissions[0]
    result = entity["data"]
    require(
        result["verified"] and result["plan_digest"] == plan_digest,
        "候选规则与原需求不匹配",
    )
    reference = result.pop("output")
    data = client.post("/materials/content", {**scope, "reference": reference})
    require(digest(data) == result["sha256"] == reference["sha256"], "取回文件内容不符")
    result["output_base64"] = base64.b64encode(data).decode()
    audit = verify(
        {
            "materials": request["materials"],
            "day": day,
            "plan": plan,
            "output": {
                "name": reference["name"],
                "sha256": reference["sha256"],
                "content_base64": result["output_base64"],
            },
        }
    )
    result["trial"] = {
        "archive_sha256": digest(archive),
        "review_digest": review["review_digest"],
        "signature": review["signature"]["status"],
        "audit": audit,
        "package_digest": installed["digest"],
        "project_id": project,
        "epoch": epoch,
        "standard_ref": defaults["standard_ref"],
        "workflow_ref": instance["workflow_ref"],
        "work_configuration_ref": config["id"],
        "execution_id": root,
        "origin": entity["origin"],
        "input_digests": [m["sha256"] for m in refs],
        "artifact_sha256": reference["sha256"],
    }
    return result


def main():
    try:
        request = json.load(sys.stdin)
        expected = request.pop("expected", None)
        with isolated_host(Path(request["host"])) as client:
            result = trial(client, request)
        # Only after the isolated Host and all its workers have exited is
        # the independent answer read by the verifier.
        if expected is not None:
            result["trial"]["comparison"] = compare_expected(
                expected, base64.b64decode(result["output_base64"])
            )
        print(
            json.dumps(
                {"ok": True, "result": result}, ensure_ascii=False, allow_nan=False
            )
        )
    except Invalid as error:
        print(json.dumps({"ok": False, "error": error.details}, ensure_ascii=False))
    except Exception as error:  # noqa: BLE001 - JSON boundary must not echo uploaded content.
        print(
            json.dumps(
                {
                    "ok": False,
                    "error": {
                        "code": "trial_failed",
                        "message": "隔离试装未完成",
                        "location": type(error).__name__,
                    },
                },
                ensure_ascii=False,
            )
        )


if __name__ == "__main__":
    main()
