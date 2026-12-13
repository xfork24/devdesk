"""N17/N18 and X18 rehearsal. Use two new local Hosts, never an existing project."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import json
import subprocess
from pathlib import Path
from uuid import uuid4

from domain_model_contract import Client, ROOT, activate, build, install, sha256, start, stop

MODELS = ROOT / "tests/fixtures/domain-models"
BUSINESS = {"venue-booking": ("booking", "available"), "campaign-review": ("material", "licensed")}
PUBLIC = {"campaign": "public-001", "version": 1, "slot": "2030-04-25T16:00:00Z"}


def disclosed(model, value):
    fields = model["deliveries"]["receipt"]["fields"]
    result = {key: value[key] for key in fields}
    if (set(result) != set(PUBLIC) or type(result["version"]) is not int or result["version"] < 1
            or any(not isinstance(result[k], str) or not result[k].strip() for k in ("campaign", "slot"))):
        raise ValueError("Invalid public handoff")
    return result


def check_pair(first, second):
    if set(first) != set(PUBLIC) or first != second:
        raise ValueError("Wrong activity, slot, version or disclosure")
    return first


def setup(stack, binary, out, name):
    directory = out / name
    directory.mkdir()
    path = MODELS / (name + ".json")
    model = json.loads(path.read_text())
    source, archive = build(ROOT / "sdk/domain", path, directory, "package")
    process, origin = start(binary, directory / "data", None, directory)
    stack.callback(stop, process)
    api = Client(origin)
    package = install(api, archive)
    epoch = activate(api, package)
    project = api.call("domain.project.create", epoch=epoch, title=model["domain"]["name"],
                       command_id=uuid4().hex)["id"]
    scope = dict(project_id=project, epoch=epoch)
    key, condition = BUSINESS[name]
    data = {**PUBLIC, condition: True, "basis": "local-only-" + name}
    # The package Worker, including its negative guards, runs outside the compiler.
    script = """
    import assert from "node:assert/strict";
    import {handlers} from "./runtime/worker.mjs";
    const [name, guard, data, fields] = JSON.parse(process.argv[1]);
    const gate = handlers[name+".gate"], publish = handlers[name+".publish"];
    assert.deepEqual(gate(data),data);
    assert.throws(()=>gate({...data,[guard]:false}),{code:"condition_failed"});
    assert.throws(()=>publish({...fields,ready:false}),{code:"condition_failed"});
    assert.deepEqual(publish({...fields,ready:true}),fields);
    """
    subprocess.run(["node", "--input-type=module", "-e", script,
                    json.dumps([name, condition, data, PUBLIC])], cwd=source, check=True, timeout=10)
    type_ref = f"{name}.{key}:1"
    entity = api.call("domain.entity.put", **scope, type_ref=type_ref, entity_id=str(uuid4()),
                      expected_revision=0, data=data, command_id=uuid4().hex)
    def records():
        return api.call("query.domain.entities", **scope, types=[type_ref], limit=20)["records"]
    initial = records()
    assert len(initial) == 1 and initial[0]["id"] == entity["id"]
    wrong = next(other for other in BUSINESS if other != name)
    try:
        api.call("domain.entity.put", **scope, type_ref=f"{wrong}.{BUSINESS[wrong][0]}:1",
                 entity_id=str(uuid4()), expected_revision=0, data=data, command_id=uuid4().hex)
    except RuntimeError as exc:
        rejected = str(exc)
        assert "not_found" in rejected, rejected
    else:
        raise AssertionError("Foreign entity accepted")
    assert initial == records()
    revision = api.call("query.workspace", domain_epoch=epoch, project_id=project)["active_project"]["revision"]
    result = dict(domain=name, model_sha=sha256(path), archive_sha=sha256(archive), digest=package["digest"],
                  epoch=epoch, project=project, owner=entity["id"], rejected=rejected,
                  shared=disclosed(model, initial[0]["data"]))
    def submit():
        goal = model["domain"]["name"] + "，核对项目中申请 " + entity["id"] + "，仅签发许可字段。"
        params = dict(**scope, user_request=goal, mode="agent_auto", command_id=uuid4().hex,
                      expected_revision=revision)
        receipt = api.call("domain.workflow.start", **params)
        assert receipt["planning"] and receipt["digest"] == package["digest"] and receipt["project_id"] == project
        assert api.call("domain.workflow.start", **params) == receipt
        return receipt
    return result, submit


def run(binary, out, reserve):
    out.mkdir()
    with ExitStack() as stack:
        pair = [setup(stack, binary, out, name) for name in BUSINESS]
        left, right = [result["shared"] for result, _ in pair]
        assert check_pair(left, right) == PUBLIC
        for bad in (dict(right, version=2), dict(right, basis="private")):
            try:
                check_pair(left, bad)
            except ValueError:
                continue
            raise AssertionError("Mismatched proof accepted")
        if reserve:
            with ThreadPoolExecutor(max_workers=2) as pool:
                requests = [pool.submit(submit) for _, submit in pair]
                for (result, _), request in zip(pair, requests, strict=True):
                    result["reservation"] = request.result()
            assert len({item["reservation"]["execution_id"] for item, _ in pair}) == 2
        (out / "pair.json").write_text(json.dumps(
            {"sites": [result for result, _ in pair], "formal": False}, ensure_ascii=False, indent=2))
    print("Two independent project objects and restricted handoff verified", out)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--reserve", action="store_true", help="Also submit both public goals to agent_auto")
    args = parser.parse_args()
    run(args.host.resolve(), args.out.resolve(), args.reserve)
