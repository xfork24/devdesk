"""Run a compiled report in a disposable loopback Host with a fresh credential."""

import base64
import datetime as dt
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
from contextlib import contextmanager, nullcontext, ExitStack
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
def isolated_host(binary, *, web=None, directory=None):
    require(binary.is_absolute() and binary.is_file(), "需要已安装的 Host 可执行文件")
    with (nullcontext(directory) if directory else tempfile.TemporaryDirectory(prefix="devdesk-trial-")) as directory:
        root = Path(directory)
        token = secrets.token_hex(32)
        # Only this Host reads it: `services/runner/trial.rs`, `service_scenarios.py`.
        control = root / "trial-control.json"
        env = {
            "PATH": os.environ.get("PATH", os.defpath),
            "LANG": "en_US.UTF-8",
            "HOME": directory,
            "TMPDIR": directory,
            "DEVDESK_ACCESS_TOKEN": token,
            "DEVDESK_ISOLATED_TRIAL": str(control),
            "DEVDESK_SDK": str(SDK),
            "DEVDESK_PYTHON": sys.executable,
        }
        endpoint = os.environ.get("DOCKER_HOST", "")
        if endpoint.startswith("unix:///"):
            env["DOCKER_HOST"] = endpoint
        # The same model names and endpoints behind L1 ocr.local/1 and
        # ocr.lighton/1 as the delegating Host, where it overrides them.
        for name in (
            "DEVDESK_LOCAL_OCR_MODEL",
            "DEVDESK_LOCAL_OCR_ENDPOINT",
            "DEVDESK_LIGHTON_OCR_MODEL",
            "DEVDESK_LIGHTON_OCR_ENDPOINT",
        ):
            if os.environ.get(name):
                env[name] = os.environ[name]
        log = root / "host.log"
        with log.open("w") as output:
            host = subprocess.Popen(
                [
                    str(binary),
                    *(["--web-dir", web] if web else []),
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
                        # Registration of a packaged worker can use its full
                        # 45 s description budget on a cold local daemon.
                        client = Client(bound[0], token, timeout=52)
                        client.control = control
                        if web:
                            from functools import partial

                            from trial_web import probe

                            client.browser_trial = partial(probe, client, token, root)
                        yield client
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


@contextmanager
def service_host(binary):
    """A persistence case may restart only its own disposable Host."""
    with tempfile.TemporaryDirectory(prefix="devdesk-trial-") as directory, ExitStack() as stack:
        def start():
            stack.close()
            client = stack.enter_context(isolated_host(binary, directory=directory))
            # Every client can restart its Host: one trial restarts while a
            # request waits and again after a result was written.
            client.restart = start
            return client

        yield start()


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
            "documents.py",
            "office_documents.py",
            "office.py",
            "ocr_engines.py",
            "recognize.swift",
            "inputs.py",
            "run.py",
            "report.py",
            "verify.py",
            "trial.py",
            "trial_web.py",
            "trial-web.mjs",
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
    # Only the public build requests this. A trial with an independently
    # supplied answer runs once and never exports its batch records.
    capture = request.get("batch_evidence") is True
    receipts = {}
    batch = (client, scope, defaults, refs, info)
    if capture:
        # Version 1 report sources explicitly bind a required date column.
        # Keep every workbook byte and change only the requested date.
        when = dt.date.fromisoformat(day)
        other = when + dt.timedelta(days=1 if when < dt.date.max else -1)
        _, receipts["wrong_day"] = run_batch(
            *batch, other.isoformat(), 1, capture, reject=True
        )

    entity, original = run_batch(*batch, day, 1, capture)
    root = entity["origin"]["root_id"]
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
        "workflow_ref": original["workflow_ref"],
        "work_configuration_ref": original["work_configuration_ref"],
        "execution_id": root,
        "origin": entity["origin"],
        "input_digests": [m["sha256"] for m in refs],
        "artifact_sha256": reference["sha256"],
    }
    if capture:
        receipts["corrected"] = original
        successor, receipts["resubmitted"] = run_batch(*batch, day, 2, capture)
        # Identical bytes can share a sealed material, but both business
        # records must remain separately addressable after resubmission.
        new = successor["data"]
        previous = client.call(
            "query.domain.entity",
            epoch=epoch,
            project_id=project,
            entity_id=entity["id"],
        )
        require(
            new["verified"]
            and new["plan_digest"] == plan_digest
            and new["sha256"] == reference["sha256"]
            and successor["id"] != previous["id"]
            and previous["origin"] == entity["origin"]
            and previous["data"]["output"] == reference,
            "重交结果、规则或成品身份不符",
        )
        for label, book in [("current", successor), ("previous", previous)]:
            ref = book["data"]["output"]
            payload = client.post("/materials/content", {**scope, "reference": ref})
            require(
                digest(payload) == ref["sha256"] == result["sha256"],
                "重交后取回内容不符",
            )
            receipts["resubmitted"][label + "_download"] = {
                "workbook_id": book["id"],
                "material_id": ref["material_id"],
                "sha256": digest(payload),
            }
        for key, receipt in receipts.items():
            receipt.update(
                source="isolated_host_rpc",
                case=key,
                archive_sha256=digest(archive),
                project_id=project,
                plan_digest=plan_digest,
                input_digests=result["trial"]["input_digests"],
            )
        if hasattr(client, "browser_trial"):
            receipts["resubmitted"]["web"] = client.browser_trial(
                project, request, refs, reference
            )
        result["batch_evidence"] = receipts
    return result


def run_batch(
    client, scope, defaults, refs, info, day, revision, capture, *, reject=False
):
    """Retain the actual RPC records needed after the isolated Host exits."""
    epoch = scope["domain_epoch"]
    project = scope["project_id"]
    owner = {"epoch": epoch, "project_id": project, "entity_id": str(uuid4())}
    data = {"materials": refs, "revision": revision, "day": day}
    entity = client.call(
        "domain.entity.put",
        **owner,
        expected_revision=0,
        type_ref=f"{info['id']}.batch:{info['revision']}",
        command_id="report-put-" + owner["entity_id"],
        data=data,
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
    launch = dict(
        **owner,
        expected_revision=entity["revision"],
        command_id="report-run-" + entity["id"],
        work_configuration_ref=config["id"],
    )
    starts = [
        client.call("domain.workflow.start", **launch)
        for _ in range(2 if capture else 1)
    ]
    root = starts[0]["execution_id"]
    require(all(s["execution_id"] == root for s in starts), "重复启动产生不同执行")
    deadline = time.monotonic() + 35
    while True:
        view = client.call(
            "query.domain.workflow", epoch=epoch, project_id=project, execution_id=root
        )
        instance = view["runtime"]
        if instance["status"] in ("completed", "failed", "cancelled", "blocked"):
            break
        # Child failure is visible before the next scheduler tick closes
        # the parent. Never freeze a still-running root as rejection proof.
        if (
            any(
                step["status"]
                in ("waiting_input", "needs_input", "needs_reconciliation")
                for step in instance["steps"]
            )
            and instance["status"] != "running"
        ):
            break
        require(time.monotonic() < deadline, "试装未按时完成", root, "trial_failed")
        time.sleep(0.15)
    require(
        instance["workflow_ref"] == defaults["workflow_ref"]
        and instance["root_instance_id"] == root
        and instance["owner_id"] == entity["id"]
        and instance["inputs"]["request"] == data,
        "试装实际版本、批次或原件不符",
    )
    steps = instance["steps"]
    # A rejected aggregate can leave later steps unstarted. Inspect the
    # actual rejecting step, not the final position in the frozen plan.
    last = next(
        (
            step
            for step in steps
            if step["status"] in ("failed", "needs_input", "waiting_input")
        ),
        steps[-1] if steps else {},
    )
    if instance["status"] != "completed" and not reject:
        raise Invalid(
            last.get("reason") or "试装步骤未通过",
            last.get("step", root),
            "trial_failed",
        )
    submissions = client.call(
        "query.domain.entities",
        project_id=project,
        epoch=epoch,
        types=[f"{info['id']}.workbook:{info['revision']}"],
    )["records"]
    matches = [s for s in submissions if s["origin"]["root_id"] == root]
    if reject:
        reason = "业务日期与报表日不一致" if reject is True else reject
        require(
            instance["status"] in ("failed", "blocked", "needs_input", "waiting_input")
            and last.get("status") in ("failed", "needs_input", "waiting_input")
            and reason in (last.get("reason") or "")
            and (not submissions if reject is True else not matches)
            and not any(s["outputs"] for s in steps),
            "异常批次未按约定拒收或产生了结果",
            last.get("reason", root),
            "trial_failed",
        )
    else:
        require(
            len(matches) == 1
            and len(submissions) == revision
            and matches[0]["origin"]["owner_id"] == entity["id"],
            "缺少批次的唯一制表结果",
        )
    record = {
        "workflow_ref": instance["workflow_ref"],
        "work_configuration_ref": config["id"],
    }
    if capture:
        history = client.call(
            "query.work_configuration", **scope, owner_id=entity["id"]
        )["history"]
        require(
            {r["data"]["instance_id"] for r in history} == {root}
            and all(
                r["data"]["standard_ref"] == defaults["standard_ref"] for r in history
            ),
            "冻结工单与唯一执行不一致",
        )
        record.update(
            day=day,
            revision=revision,
            owner_id=entity["id"],
            execution_id=root,
            status=instance["status"],
            command_id=launch["command_id"],
            starts=starts,
            standard_ref=defaults["standard_ref"],
            history=[
                {key: r[key] for key in ("id", "revision", "content_hash")}
                | {"instance_id": r["data"]["instance_id"]}
                for r in history
            ],
            steps=[
                {
                    key: step[key]
                    for key in (
                        "id",
                        "step",
                        "status",
                        "reason",
                        "outputs",
                        "tool_call_id",
                    )
                }
                for step in steps
            ],
            workbooks=[
                {
                    "id": s["id"],
                    "origin": s["origin"],
                    "sha256": s["data"]["sha256"],
                    "material_id": s["data"]["output"]["material_id"],
                }
                for s in matches
            ],
        )
    return (matches[0] if matches else None), record


def main():
    try:
        request = json.load(sys.stdin)
        expected = request.pop("expected", None)
        require(
            expected is None or not request.get("batch_evidence"),
            "留验试装不得导出批次",
        )
        web = (
            os.environ.get("DEVDESK_TRIAL_WEB")
            if request.get("batch_evidence")
            else None
        )
        with isolated_host(Path(request["host"]), web=web) as client:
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
