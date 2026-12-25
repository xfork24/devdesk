"""Live isolated trials. From repository root, PYTHONPATH=. python tests/live/assistant_pilot.py <scenario>."""

import base64
import hashlib
import http.cookiejar
import io
import json
import os
import subprocess
import sys
import tempfile
import time
import urllib.parse
import urllib.request
import uuid
from pathlib import Path

from assistant_fixtures import extension, package

from scripts.release.assistant_pilot import Request, authorize, drain, git, sha

if __name__ != "__main__" or not __debug__:
    raise RuntimeError("Run the acceptance script directly with assertions enabled")
recipe = sys.argv[1]
assert recipe in ("matrix", "chain", "ocr", "drafts", "extension", "host")
uid = lambda: str(uuid.uuid4())
token = uid() + uid()
with tempfile.TemporaryDirectory(prefix="devdesk-assistant-probe-") as tmp:
    host_env = {
        **os.environ,
        "DEVDESK_ACCESS_TOKEN": token,
        "DEVDESK_SDK": os.path.abspath("sdk/domain"),
        "DEVDESK_ASSISTANT_PILOT": str(Path(tmp).resolve() / "handoff"),
    }
    baseline = Path("target/debug/devdesk-host").resolve()
    p = subprocess.Popen(
        [baseline, "--data", tmp, "--port", "0"],
        env=host_env,
        stdout=subprocess.PIPE,
        text=True,
    )
    try:
        url = next(l.strip() for l in p.stdout if l.startswith("http://")).rstrip("/")
        client = urllib.request.build_opener(
            urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar())
        )

        def req(path, body=None):
            data = (
                None
                if body is None
                else body
                if isinstance(body, bytes)
                else json.dumps(body).encode()
            )
            with client.open(
                urllib.request.Request(
                    url + path,
                    data,
                    headers={
                        "Content-Type": "application/octet-stream"
                        if isinstance(body, bytes)
                        else "application/json",
                        "Origin": url,
                    },
                ),
                timeout=240,
            ) as res:
                return json.loads(res.read() or b"{}")

        req("/session", {"access_token": token})
        for _ in range(200):
            cap = req("/capabilities?detail=1")
            if cap["lifecycle"]["status"] == "ready" and not cap["setup_required"]:
                break
            time.sleep(0.1)
        else:
            raise RuntimeError("Host not ready")
        print(
            "ready",
            cap["version"],
            cap["discovery"]["handlers"]["material.process"],
            flush=True,
        )

        def rpc(method, **params):
            r = req(
                "/rpc", {"jsonrpc": "2.0", "id": 1, "method": method, "params": params}
            )
            if "error" in r:
                raise RuntimeError(method, str(r["error"])[:540])
            return r["result"]

        def operations():
            import sqlite3

            records = []
            for f in Path(tmp).rglob("*.sqlite*"):
                if f.suffix not in (".sqlite", ".sqlite3"):
                    continue
                with sqlite3.connect(f.as_uri() + "?mode=ro", uri=True) as db:
                    if db.execute(
                        "SELECT 1 FROM sqlite_master WHERE name='extension_state'"
                    ).fetchone():
                        records.extend(
                            json.loads(r[0])
                            for r in db.execute(
                                "SELECT value FROM extension_state WHERE extension_id='devdesk.assistant.v1'"
                            )
                        )
            print(
                "operations",
                [
                    (r["route"], r["status"], r["id"], str(r.get("result"))[:250])
                    for r in records
                ],
                flush=True,
            )
            return records

        def review(route):
            r = next(
                i
                for i in operations()
                if i["route"] == route and i["status"] == "awaiting_approval"
            )
            print("review", r["args"])
            return r

        def command(method, target, rev, **payload):
            return rpc(
                method,
                scope="global",
                target=target,
                expected_revision=rev,
                command_id=uid(),
                payload=payload,
            )["id"]

        def chat(prompt, sid=None, agent="pi-glm-5-3-flash", **opts):
            sid = sid or command(
                "session.open",
                "global",
                0,
                agent=f"builtin-devdesk-agent-assistant-{agent}:1",
                force_new=True,
            )
            query = lambda: rpc("query.session", scope="global", id=sid, limit=100)
            tid = command(
                "conversation.send",
                sid,
                query()["session"]["revision"],
                input=prompt,
                client_message_id=uid(),
                **opts,
            )
            print("started", sid, tid, flush=True)
            for _ in range(400):
                time.sleep(1)
                st = rpc("query.session", scope="global", id=sid, limit=500)
                t = next(i for i in st["turns"] if i["id"] == tid)
                if t["status"] in [
                    "completed",
                    "failed",
                    "cancelled",
                    "needs_reconciliation",
                ]:
                    break
            frozen = st["current_runtime_binding"]["agent_configuration"]
            print(
                "turn",
                t["status"],
                frozen["agent_revision_id"],
                frozen["model_revision_id"],
                frozen["harness_revision_id"],
                flush=True,
            )
            if t["status"] != "completed":
                raise RuntimeError("failed")
            return sid

        if recipe == "matrix":

            def create(kind, **payload):
                return rpc(
                    kind + ".create",
                    command_id=uid(),
                    scope="global",
                    payload={"scope": "global", "data": {}, **payload},
                )["id"]

            for harness in ["pi", "dsh"]:
                data = json.loads(
                    Path(
                        f"kernel/core/capabilities/builtin-devdesk-capability-assistant-{harness}-glm-5-3-flash-v1.json"
                    ).read_text()
                )
                args = {
                    k: data[k]
                    for k in (
                        "harness_ref",
                        "model_ref",
                        "role_refs",
                        "spec_refs",
                        "tools",
                        "skills",
                    )
                }
                name = "Global pilot " + harness
                if harness == "pi":
                    try:
                        create(
                            "capability",
                            name=name + " invalid",
                            **{
                                **args,
                                "model_ref": "builtin-model-gpt-6-3-astra-high:1",
                            },
                        )
                    except RuntimeError as ex:
                        assert "兼容" in str(ex)
                        print("incompatible", ex)
                    else:
                        raise AssertionError("incompatible model")
                cap_id = create("capability", name=name, **args)
                agent = create(
                    "agent",
                    name=name,
                    role_ref=args["role_refs"][0],
                    capability_ref=cap_id,
                )
                sid = command("session.open", "global", 0, agent=agent, force_new=True)
                print("created", agent, cap_id, sid, harness)
                chat(
                    "请简述 DevDesk Host 的四层分工，调用目录查询 L2 层服务总数，再用配置目录查询助手角色。请简答。",
                    sid,
                )
                st = rpc("query.session", scope="global", id=sid, limit=500)
                b = st["current_runtime_binding"]["agent_configuration"]
                keys = ["agent_revision_id", "harness_revision_id", "model_revision_id"]
                print("actual", [b.get(k) for k in keys])
                assert [b.get(k) for k in keys] == [
                    agent,
                    args["harness_ref"],
                    args["model_ref"],
                ]
                assert set(args["tools"]).issubset(set(b["tool_revisions"]))
                assert any(
                    e["kind"] == "tool" and "capability_search" in e["content"]
                    for e in st["events"]
                )
        elif recipe == "chain":
            extension(rpc, tmp)
            project = package(rpc, tmp)
            sid = chat(
                "请用刚登记的工具把 4.25 海里的航行距离折算成米，然后把换算的米数作为标题，通过港口收文项目的来件登记服务登记，选择 interactive 模式，由内部复核服务完成复核。需要批准时把操作号给我。",
                agent=os.environ.get("PILOT_AGENT", "pi-glm-5-3-flash"),
            )
            op = review("submit")
            assert (
                op["args"]["project_id"] == project
                and "7871" in op["args"]["input"]["title"]
            )
            assert any(
                i["route"] == "extension"
                and i["result"]["meters"] == 7871
                and i["result"]["proof"] == i["id"]
                for i in operations()
            )
            chat("/approve " + op["id"], sid)
            accepted = next(r for r in operations() if r["id"] == op["id"])
            assert accepted["status"] == "accepted"
            same = rpc("service.submit", **accepted["target"])
            assert same["request_id"] == accepted["result"]["request_id"]
            params = {
                "project_id": project,
                "service": "intake-register.register",
                "version": 1,
                "request_id": accepted["result"]["request_id"],
            }
            for _ in range(75):
                info = rpc("service.get", **params)
                if info["status"] == "waiting_interaction":
                    break
                time.sleep(0.4)
            print(
                "waiting",
                info["status"],
                info.get("interaction"),
                info.get("last_step_error"),
            )
            assert info["status"] == "waiting_interaction"
            question = info["interaction"]
            rpc(
                "service.respond",
                **params,
                command_id=uid(),
                interaction_id=question["interaction_id"],
                revision=question["revision"],
                action="confirm",
                answer={},
            )
            for _ in range(60):
                info = rpc("service.get", **params)
                if info["status"] == "completed":
                    break
                time.sleep(0.5)
            print("receipt", info["status"], info["result"])
            assert info["result"]["title"] == "7871" and info["result"]["confirmed"]
            extension(rpc, tmp, 2)
            chat(
                "刚才的换算工具升级了，请通过新版本计算 8.5 海里，返回实测版本和米数。",
                sid,
            )
            assert any(
                i["route"] == "extension"
                and i.get("result", {}).get("version") == 2
                and i["result"]["meters"] == 15742
                for i in operations()
            )
            rpc("extension.external.unregister", id="harbor.measure")
            chat(
                "我刚刚停用了该扩展。再检索一次当前的海里换算，确认已撤下，不可直接计算或推测。",
                sid,
            )
            assert (
                len(
                    [
                        i
                        for i in operations()
                        if i["route"] == "extension" and i["status"] == "completed"
                    ]
                )
                == 2
            )
        elif recipe == "ocr":
            from PIL import Image, ImageDraw, ImageFont

            sid = command(
                "session.open",
                "global",
                0,
                agent="builtin-devdesk-agent-assistant-pi-glm-5-3-flash:1",
                force_new=True,
            )
            img = Image.new("RGB", (650, 135), "white")
            ImageDraw.Draw(img).text(
                (32, 23),
                "DEV 58217",
                fill="black",
                font=ImageFont.truetype(
                    "/System/Library/Fonts/Supplemental/Arial.ttf", 76
                ),
            )
            buf = io.BytesIO()
            img.save(buf, format="PNG")
            b = buf.getvalue()
            sha = hashlib.sha256(b).hexdigest()
            project = "00000000-0000-4000-8000-000000000000"
            scope = {"project_id": project, "discussion_id": sid}
            info = rpc(
                "material.begin",
                **scope,
                command_id=uid(),
                purpose="discussion:" + scope["discussion_id"],
                name="sample.png",
                sha256=sha,
                size=len(b),
            )
            args = dict(**scope, upload_id=info["upload_id"])
            req(
                "/materials/chunk?"
                + urllib.parse.urlencode(dict(**args, offset=0, sha256=sha)),
                b,
            )
            ref = rpc("material.commit", **args)

            chat(
                "测试下基于 GLM-OCR 的 L1 层 OCR 服务，处理上传的图片。先执行本机识别方案查询，再选匹配的模型。不要自动切换，给我待批准的操作号。",
                sid,
                materials=[ref],
            )
            op = review("material")
            assert (
                op["target"]["ocr"]["profile"] == "ocr.local"
                and op["target"]["materials"][0]["sha256"] == sha
            )
            chat("/approve " + op["id"], sid)
            out = next(i for i in operations() if i["id"] == op["id"])
            print("OCR", str(out["result"])[:1700])
            assert (
                out["status"] == "completed"
                and "58217" in str(out["result"])
                and "glm-ocr" in str(out["result"]).lower()
            )
        else:
            queue = Path(tmp).resolve() / "handoff"
            domain = "software-development"
            archive = base64.b64encode(
                Path(
                    "tests/fixtures/domain-packages/software-development-current.zip"
                ).read_bytes()
            ).decode()
            audit = rpc("domain.review", archive=archive)
            digest = rpc(
                "domain.install",
                archive=archive,
                approved_review_digest=audit["review_digest"],
            )["digest"]
            epoch = rpc("query.domain.active", domain_id=domain)["epoch"]
            epoch = rpc("domain.activate", digest=digest, epoch=epoch)["epoch"]
            pid = rpc(
                "domain.project.create",
                domain_id=domain,
                epoch=epoch,
                title="DevDesk Pilot",
                command_id=uid(),
            )["id"]
            print("project", pid, digest)
            if recipe == "drafts":
                authorize(
                    queue,
                    Path.cwd(),
                    pid,
                    "configured-operator",
                    "host",
                    {},
                    package_digest=digest,
                )
                sid = chat(
                    "请查平台能力目录及服务，评估开发一个提供通用翻译服务的合规领域包。按平台分层分析复用缺口，在已授权的软件开发项目中按依赖顺序登记 Feature 草稿，不要启动工作流。请给我待批准编号。"
                )
                op = review("drafts")
                assert len(op["args"]["input"]["items"]) == 2
                chat("/approve " + op["id"], sid)
                accepted = next(i for i in operations() if op["id"] == i["id"])
                drafts = accepted["result"]["drafts"]
                assert drafts[1]["relations"]["predecessor"] == [drafts[0]["entity_id"]]
                for d in drafts:
                    print("work", d)
                    detail = rpc(
                        "query.domain.entity",
                        project_id=pid,
                        epoch=epoch,
                        entity_id=d["entity_id"],
                    )
                    assert d["title"] in str(detail)
            else:
                root = Path(tmp).resolve()
                queue = root / "handoff"
                repo = root / "devdesk"
                checkout = root / "implementation"
                subprocess.run(
                    ["git", "clone", "--quiet", "--shared", ".", repo], check=True
                )
                if recipe == "host":
                    name = "crates/host/src/main.rs"
                    excerpt = '    if let Some(discovery) = discovery {\n        body["discovery"] = json!(discovery);\n    }\n    Json(body).into_response()'
                    prompt = '请通过已授权的 DevDesk 仓库试点功能，读取可改片段，亲自修改 Host 的 Rust 代码，让 detail 模式返回 capabilities 时在原 discovery 赋值后新增一行顶层字段 assistant_trial，字符串值为 "verified-73"。申请重启部署，等待我的批准。请给操作号。'
                else:
                    name = "extensions/harbor/measure.py"
                    excerpt = "def convert(n):\n    return round(n * 1800)\n"
                    file = repo / name
                    file.parent.mkdir()
                    file.write_text(excerpt)
                    git(repo, "add", name)
                    git(
                        repo,
                        "-c",
                        "user.email=pilot@localhost",
                        "-c",
                        "user.name=Pilot",
                        "commit",
                        "-m",
                        "Seed a pilot extension",
                    )
                    prompt = "读取已授权的 DevDesk 仓库试点源码，亲自把新海里换算扩展改正确。1 海里应该等于 1852 米，结果四舍五入，用最小替换修改常数。申请热部署，请给出批准操作号。"
                authorize(
                    queue,
                    repo,
                    pid,
                    "configured-operator",
                    recipe,
                    {name: excerpt},
                    package_digest=digest,
                )
                sid = chat(prompt)
                op = review("release")
                change = op["args"]["input"]
                assert change["path"] == name
                updated = excerpt.replace(change["before"], change["after"], 1)
                print("REVIEW", repr(updated))
                if recipe == "host":
                    expected = excerpt.replace(
                        "json!(discovery);",
                        'json!(discovery);\n        body["assistant_trial"] = json!("verified-73");',
                    )
                    assert "".join(updated.split()) == "".join(expected.split())
                else:
                    assert updated == excerpt.replace("1800", "1852")
                chat("/approve " + op["id"], sid)
                job = Request(queue, op["id"])
                body = json.loads(job.request.read_text())
                assert body["session"] == sid and body["change"] == change
                draft = body["work"]["drafts"][0]
                assert draft["project_id"] == pid and draft["title"] in str(
                    rpc(
                        "query.domain.entity",
                        project_id=pid,
                        epoch=epoch,
                        entity_id=draft["entity_id"],
                    )
                )
                print("engineering work", draft)
                digest = sha(job.request.read_bytes())
                result = job.claim(repo, checkout, digest)
                assert job.claim(repo, checkout, digest) == result
                commit = result["commit"]
                print("implemented", commit, job.id, flush=True)
                instance = cap["lifecycle"]["instance_id"]
                if recipe == "host":
                    # Do not replace the worktree's running binary or the saved baseline.
                    target = Path("target").resolve()
                    env = {
                        **os.environ,
                        "CARGO_TARGET_DIR": str(target / "pilot-build"),
                    }
                    subprocess.run(
                        [
                            "cargo",
                            "build",
                            "--offline",
                            "--locked",
                            "-p",
                            "devdesk-host",
                            "--quiet",
                        ],
                        cwd=checkout,
                        env=env,
                        check=True,
                    )
                    artifact = Path(env["CARGO_TARGET_DIR"]) / "debug/devdesk-host"
                else:
                    artifact = checkout / name
                proof = json.loads(
                    subprocess.check_output(
                        [
                            "node",
                            "--input-type=module",
                            "-e",
                            """import {proof} from './scripts/release/platform-release.mjs';import {generateKeyPairSync} from 'node:crypto';const {privateKey,publicKey}=generateKeyPairSync('ed25519'); console.log(JSON.stringify({identity:proof(process.argv[1],process.argv[2],privateKey),publisher:publicKey.export({type:'spki',format:'der'}).subarray(-32).toString('base64')}))""",
                            artifact,
                            commit,
                        ]
                    )
                )

                def verify(file, rev):
                    assert (
                        rev == commit
                        and sha(file.read_bytes()) == proof["identity"]["sha256"]
                    )
                    subprocess.run(
                        [
                            "node",
                            "--input-type=module",
                            "-e",
                            """import {check} from './scripts/release/platform-release.mjs'; const {identity,publisher}=JSON.parse(process.argv[2]);check(process.argv[1],identity,publisher);""",
                            file,
                            json.dumps(proof),
                        ],
                        check=True,
                    )

                port = str(urllib.parse.urlparse(url).port)

                def restart(file):
                    global p, client
                    p = subprocess.Popen(
                        [file, "--port", port, "--data", tmp],
                        env=host_env,
                        stdout=subprocess.PIPE,
                        text=True,
                    )
                    assert (
                        next(
                            l.strip() for l in p.stdout if l.startswith("http://")
                        ).rstrip("/")
                        == url
                    )
                    client = urllib.request.build_opener(
                        urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar())
                    )
                    req("/session", {"access_token": token})
                    for _ in range(300):
                        if req("/capabilities")["lifecycle"]["status"] == "ready":
                            return
                        time.sleep(0.2)
                    raise RuntimeError("unhealthy")

                def ensure_history():
                    st = rpc("query.session", scope="global", id=sid)
                    assert len(st["turns"]) >= 2 and any(
                        t["id"] == body["turn"] and t["status"] == "completed"
                        for t in st["turns"]
                    )
                    return req("/capabilities?detail=1")

                def promote(original, file):
                    verify(file, commit)
                    if recipe == "host":
                        drain(req, p, original)
                        restart(file)
                    else:
                        extension(
                            rpc, root, 1, file.read_text().split("return ")[1].strip()
                        )

                def probe():
                    new = ensure_history()
                    if recipe == "host":
                        assert new["assistant_trial"] == "verified-73"
                    else:
                        chat(
                            "请立即查找并实调刚热部署的海上里程换算，输入 9.25 海里，给出米数、版本和调用证据。",
                            sid,
                        )
                        assert any(
                            o["route"] == "extension" and o["result"]["meters"] == 17131
                            for o in operations()
                        )
                    return new["lifecycle"]["instance_id"]

                def restore():
                    if recipe == "host":
                        if p.poll() is None:
                            drain(
                                req, p, req("/capabilities")["lifecycle"]["instance_id"]
                            )
                        restart(baseline)
                    else:
                        rpc("extension.external.unregister", id="harbor.measure")
                    return ensure_history()["lifecycle"]["instance_id"]

                def submit():
                    return job.adopt(
                        commit, artifact, verify, instance, promote, probe, restore
                    )

                receipt = submit()
                print("ADOPTION", receipt, flush=True)
                assert receipt["status"] == "verified" and submit() == receipt
                chat(
                    "请用平台工具按操作号 "
                    + job.id
                    + " 读取刚才的部署回执，报告状态和实际实例。",
                    sid,
                )
                if recipe == "host":
                    drain(req, p, receipt["successor"])
                    bad = root / "failed"
                    bad.write_text("#!/bin/sh\nexit 23\n")
                    bad.chmod(0o700)
                    try:
                        restart(bad)
                    except StopIteration:
                        assert p.wait(timeout=10) == 23
                    else:
                        raise AssertionError("bad candidate started")
                print("RESTORED", restore())
                assert "assistant_trial" not in ensure_history()
                if recipe == "extension":
                    assert not any(
                        e["id"] == "harbor.measure" and e["status"] == "active"
                        for e in rpc("extension.external.list")["extensions"]
                    )
    finally:
        p.terminate()
        p.wait(timeout=10)
