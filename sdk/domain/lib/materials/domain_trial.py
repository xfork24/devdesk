"""Run a signed input/output contract against an actual disposable installation."""

import base64
import json
import sys
import time
from pathlib import Path
from uuid import uuid4
from zipfile import ZipFile

from inputs import Invalid, digest, require
from trial import isolated_host, service_host


def legacy_standard_page(archive, manifest, verification):
    """Read-only compatibility for tickets frozen before platform navigation."""
    business = next(
        (b for b in manifest.get("businesses", []) if b.get("id") == verification["business_id"]),
        None,
    )
    require(business and business.get("entry"), "签署了工作台页面，但业务没有页面入口")
    text = archive.read(business["entry"]).decode("utf-8")
    template, separator, suffix = text.rpartition("\nconst service = ")
    require(
        separator and digest(template.encode()) == "6b9fa43185799e8ba2f8d7f7fcc2820f0c6ab8459e22c6c601881e7b5e571171",
        "历史业务页面与冻结的标准模板不符",
        business["entry"],
    )
    rest = "const service = " + suffix.strip()
    prefix = "const service = "
    require(rest.startswith(prefix) and rest.endswith(";"), "标准服务页面缺少服务说明行", business["entry"])
    named = json.loads(rest[len(prefix):-1])
    require(
        named.get("id") == verification["service"] and named.get("version") == verification["version"],
        "标准服务页面指向的服务或版本与签署不同",
        business["entry"],
    )


def inspect_archive(path, verification, domain):
    # Read only known entries after Host review. Never unpack or run a build
    # script supplied in the candidate.
    with ZipFile(path) as archive:
        manifest = json.loads(archive.read("manifest.json"))
        require(manifest["id"] == domain, "候选包与签署的领域不同")
        if verification.get("kind") == "service":
            if verification.get("page") == "standard":
                legacy_standard_page(archive, manifest, verification)
            return manifest, None, []
        types = json.loads(archive.read(manifest["entity_types"]))
        flow = verification["workflow_ref"]
        binding = types[verification["input_type"]]["workflows"][flow]
        require(
            binding["outputs"]["result"] == verification["output_type"],
            "业务输入、流程或交付类型与签署不同",
        )
        retained = []
        for name in archive.namelist():
            if name.startswith("configurations/standard/") and name.endswith(".json"):
                row = json.loads(archive.read(name))
                for ref in row["root_workflow_refs"]:
                    retained.append(
                        {
                            "standard_ref": f"{row['identity']}:{row['revision']}",
                            "workflow_ref": ref,
                        }
                    )
        return manifest, binding["input"], retained


def materialize(client, scope, value):
    if isinstance(value, list):
        return [materialize(client, scope, item) for item in value]
    if not isinstance(value, dict):
        return value
    if set(value) == {"$file"}:
        return client.upload(scope, value["$file"], "input")
    return {key: materialize(client, scope, item) for key, item in value.items()}


def compare(client, scope, data, expected, capture=None):
    for key, value in expected.items():
        if key not in data:
            return False
        actual = data[key]
        if isinstance(value, dict) and set(value) == {"$sha256"}:
            require(
                isinstance(actual, dict)
                and actual.get("project_id") == scope["project_id"],
                "试装文件来源不符",
            )
            content = client.post("/materials/content", {**scope, "reference": actual})
            require(
                len(content) == actual["size"]
                and digest(content) == actual["sha256"] == value["$sha256"],
                "成品内容与预期不符",
            )
            if capture is not None:
                # The caller owns this empty scratch directory. Use only a
                # locally computed digest for file names, never domain input.
                path = capture / digest(content)
                if not path.exists():
                    with path.open("xb") as output:
                        output.write(content)
        elif json.dumps(actual, sort_keys=True) != json.dumps(value, sort_keys=True):
            return False
    return True


def exercise(client, scope, contract, port, sample, capture=None):
    args = {"project_id": scope["project_id"], "epoch": scope["domain_epoch"]}
    submitted = materialize(client, scope, sample["input"])
    owner = client.call(
        "domain.entity.put",
        **args,
        expected_revision=0,
        type_ref=contract["input_type"],
        command_id=uuid4().hex,
        entity_id=str(uuid4()),
        data=submitted,
    )
    cfg = client.call(
        "query.work_configuration", **scope, owner_id=owner["id"], view="start"
    )["configuration"]
    require(
        cfg["data"]["workflow_ref"] == contract["workflow_ref"],
        "试装项目的实际流程不同",
    )
    launch = dict(
        **args,
        expected_revision=owner["revision"],
        entity_id=owner["id"],
        work_configuration_ref=cfg["id"],
        command_id=uuid4().hex,
    )
    run = client.call("domain.workflow.start", **launch)
    require(
        client.call("domain.workflow.start", **launch) == run, "试装启动无法幂等回读"
    )
    root = run["execution_id"]
    until = time.monotonic() + 30
    while True:
        view = client.call("query.domain.workflow", **args, execution_id=root)[
            "runtime"
        ]
        if view["status"] in (
            "completed",
            "failed",
            "blocked",
            "waiting_input",
            "needs_input",
            "cancelled",
        ):
            break
        require(time.monotonic() < until, "试装执行超时", root)
        time.sleep(0.12)
    require(
        view["root_instance_id"] == root
        and view["workflow_ref"] == contract["workflow_ref"]
        and view["owner_id"] == owner["id"]
        and view["inputs"][port] == submitted,
        "试装实际执行与输入不符",
    )
    rows = client.call(
        "query.domain.entities", **args, types=[contract["output_type"]], limit=100
    )
    require(not rows.get("next_after"), "试装结果超出核验范围")
    matches = [r for r in rows["records"] if r.get("origin", {}).get("root_id") == root]
    result = {
        "workflow_ref": contract["workflow_ref"],
        "project": scope["project_id"],
        "kind": sample["kind"],
        "execution_id": root,
        "status": view["status"],
        "passed": True,
    }
    if sample["kind"] == "negative":
        rejected = next(
            (
                s
                for s in view["steps"]
                if s["status"] in ("failed", "needs_input", "waiting_input")
            ),
            None,
        )
        require(
            not matches
            and rejected
            and rejected.get("reason")
            and view["status"] != "completed"
            and sample["reason"] in rejected["reason"],
            "反例未按预期拒绝或产生了记录",
            str(rejected and rejected.get("reason"))[:200],
        )
        result["reason"] = rejected["reason"]
    else:
        require(
            view["status"] == "completed" and len(matches) == 1,
            "未获得唯一的正式试装结果",
            str([s.get("reason") for s in view["steps"]])[:200],
        )
        data = matches[0]["data"]
        require(
            compare(client, scope, data, sample["expected"], capture),
            "实际结果与独立预期不符",
            root,
        )
        result.update(entity=matches[0]["id"], actual=data)
    return result


def run(request):
    archive = Path(request["archive"])
    contract = request["verification"]
    manifest, port, retained = inspect_archive(archive, contract, request["domain"])
    capture = None
    if request.get("capture") is True:
        capture = archive.parent / "products"
        capture.mkdir(mode=0o700)
    raw = archive.read_bytes()
    launch = service_host if contract.get("kind") == "service" else isolated_host
    with launch(Path(request["host"])) as client:
        encoded = base64.b64encode(raw).decode()
        review = client.call("domain.review", archive=encoded)
        receipt = client.call(
            "domain.install",
            archive=encoded,
            approved_review_digest=review["review_digest"],
        )
        epoch = client.call(
            "domain.activate",
            digest=receipt["digest"],
            epoch=client.call("query.domain.active")["epoch"],
        )["epoch"]
        if contract.get("kind") == "service":
            from service_trial import run_services

            return run_services(
                client, manifest, contract, digest(raw), epoch, capture,
                review_ocr=capture is None and request.get("ocr_review_archive_sha256") == digest(raw),
            )
        defaults = client.call("query.domain.active")["defaults"]
        require(
            defaults["workflow_ref"] == contract["workflow_ref"],
            "正式业务入口与签署不同",
        )
        config = {
            key: defaults[key]
            for key in ("workflow_ref", "standard_ref", "orchestration")
        }
        config["role_agent_bindings"] = defaults.get("role_agent_bindings", {})
        if defaults.get("orchestrator_role_ref"):
            config["orchestrator_role_ref"] = defaults["orchestrator_role_ref"]
        primary = contract.get("trial_entry")
        if primary is None:
            require(
                config["orchestration"]["mode"] == "rust",
                "自动调度业务需要在签署定义中指定独立的离线试装入口",
            )
            primary = {**contract, "standard_ref": config["standard_ref"]}
        # Never turn an agent-led production flow into a fixed trial workflow.
        # Only the explicitly approved deterministic entry may execute here.
        projects = {}
        cases = []
        for sample in contract["cases"]:
            entry = sample.get("entry", primary)
            key = (entry["standard_ref"], entry["workflow_ref"])
            require(
                key != (config["standard_ref"], config["workflow_ref"])
                or config["orchestration"]["mode"] == "rust",
                "禁止替换正式业务的调度模式",
            )
            require(
                {"standard_ref": key[0], "workflow_ref": key[1]} in retained,
                "试装入口未包含于候选规范",
            )
            _, port, _ = inspect_archive(archive, entry, request["domain"])
            if key not in projects:
                project = client.call(
                    "domain.project.create",
                    epoch=epoch,
                    title=f"独立试装 {len(projects) + 1}",
                    command_id=uuid4().hex,
                )["id"]
                scope = {"project_id": project, "domain_epoch": epoch}
                active = client.call("query.workspace", **scope)["active_project"]
                selected = {
                    "standard_ref": key[0],
                    "workflow_ref": key[1],
                    "orchestration": {"mode": "rust"},
                    "role_agent_bindings": config["role_agent_bindings"],
                }
                client.call(
                    "project.configuration.update",
                    **scope,
                    target=project,
                    expected_revision=active["revision"],
                    command_id=uuid4().hex,
                    payload=selected,
                )
                projects[key] = scope
            cases.append(exercise(client, projects[key], entry, port, sample, capture))
        scope = projects[(primary["standard_ref"], primary["workflow_ref"])]
    return {
        "domain": {"id": manifest["id"], "version": manifest["version"]},
        "defaults": config,
        "retained": retained,
        "archive_sha256": digest(raw),
        "dependencies": manifest["requires"],
        "trial": {
            "workflow_ref": config["workflow_ref"],
            "trial_workflow_ref": primary["workflow_ref"],
            "trial_standard_ref": primary["standard_ref"],
            "project": scope["project_id"],
            "archive_sha256": digest(raw),
            "standard_ref": config["standard_ref"],
            "cases": cases,
            "passed": True,
        },
    }


if __name__ == "__main__":
    try:
        print(
            json.dumps(
                {"ok": True, "result": run(json.load(sys.stdin))}, ensure_ascii=False
            )
        )
    except Invalid as error:
        print(json.dumps({"ok": False, "error": error.details}, ensure_ascii=False))
    except (KeyError, ValueError, TypeError) as error:
        print(
            json.dumps(
                {
                    "ok": False,
                    "error": {
                        "message": "试装声明不完整",
                        "location": str(error)[:120],
                    },
                },
                ensure_ascii=False,
            )
        )
