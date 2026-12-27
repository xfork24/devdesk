"""Smoke the built cluster workbench against an authenticated Control."""

import json
import subprocess
import uuid

from domain_runtime import ROOT


def inspect(pool):
    pool.cfg["web_root"] = str(ROOT / "web/dist/core")
    pool.start("control")
    pool.start("runtime")
    rid = pool.rpc("submit", request_key=uuid.uuid4().hex, input={"title": "browser"})[
        "request_id"
    ]
    pool.wait(rid, "completed")
    history = pool.archive(rid)["events"]
    external = pool.rpc("events", request_id=rid)
    assert all("node" not in e for e in external)
    assert "content_base64" not in pool.rpc(
        "archive", "admin", request_id=rid, metadata_only=True
    )
    script = """
import { chromium } from "playwright";
import fs from "node:fs";
const {scope, rid, token, url, count, node} = JSON.parse(fs.readFileSync(0,"utf8"));
const b = await chromium.launch();
try {
    const page = await b.newPage();
    page.setDefaultTimeout(8000);
    await page.goto(url+"/cluster.html");
    await page.getByLabel("项目").fill(scope.project_id);
    await page.getByLabel("服务",{exact:true}).fill(scope.service);
    await page.getByLabel("服务版本").fill(String(scope.version));
    await page.getByLabel("访问令牌").fill(token);
    await page.getByText("进入工作台").click();
    await page.getByRole("button",{name:"调用查询"}).click();
    await page.getByLabel("调用编号").fill(rid);
    await page.getByRole("button",{name:"查找",exact:true}).click();
    await page.getByRole("button",{name:rid}).click();
    await page.getByText(count+" 条记录").waitFor();
    await page.getByText(node,{exact:false}).first().waitFor();
    await page.getByRole("button",{name:"OCR 部署策略"}).click();
    await page.getByText("读取部署策略").click();
    await page.getByLabel("项目并发").fill("2");
    await page.getByText("保存策略").click();
    await page.getByRole("status").filter({hasText:"策略版本 2"}).waitFor();
    await page.getByText("断开连接").click();
    if (await page.getByLabel("访问令牌").inputValue()) throw Error("token not cleared");
} finally { await b.close() }
"""
    subprocess.run(
        ["node", "--input-type=module", "-e", script],
        cwd=ROOT / "web",
        input=json.dumps(
            {
                "scope": pool.scope,
                "rid": rid,
                "token": pool.tokens["admin"],
                "url": pool.url,
                "count": len(history),
                "node": history[-1]["node"],
            }
        ),
        text=True,
        check=True,
        timeout=45,
    )
    policy = pool.rpc("providers", "admin")
    assert policy["revision"] == 2 and policy["policy"]["concurrency"] == 2, policy
    (pool.out / "browser.json").write_text(
        json.dumps({"request_id": rid, "events": len(history), "revision": 2})
    )
    print("Control browser read, archive metadata, policy edit and logout OK")
