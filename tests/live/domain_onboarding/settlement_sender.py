"""A26 test sender. A23 may explicitly return a *verified* defective candidate.

The only action in an ordinary comparison is sending the same revision as J2.
A manually gated second offer exists solely for an isolated fault experiment.
It reads the actual earlier report and never changes the initial business data.
"""

import base64
import os
import subprocess
import sys
from pathlib import Path

import engineering_trial as trial
from engineering_trial import load, write

DEFECT = (
    "合计13组时，前12组有结算结果，第13组丢失，日报整批校验失败。"
    "请只修复分组传递的截断，核对13组和20组完整性。保持两侧结算口径、排序、"
    "明细校验和旧版回归不变。允许修复运行入口中的截断，优先于初版草稿只改结算函数的范围。"
)


def append_repair(model):
    assert model["domain"]["id"] == trial.DOMAIN
    issue = model["workflows"]["submit"]["steps"][0]
    assert issue["arguments"]["entry"] == {"literal": trial.ENTRY}
    assert issue["arguments"]["revision"] == {"literal": 2}
    model["bindings"]["track"] = "builtin-tool-workflow-delegation-inspect:1"
    model["deliveries"].update(
        previous={
            "name": "上一次实际回报",
            "fields": {
                "request_revision": "integer",
                "report_digest": "string",
                "status": "string",
                "request_key": "string",
            },
            "producedBy": "track",
            "acceptance": "必须是本次签发的委托及原回报。",
        },
        repair={
            "name": "关联退修单",
            "fields": {"data": "object"},
            "acceptance": "保留两侧计算要求、原修订关系和实际缺陷说明。",
        },
    )
    model["workers"] = {
        "relate": {
            "fields": {
                "data": "object",
                "id": "string",
                **model["deliveries"]["previous"]["fields"],
            },
            "output": "repair",
            "select": {"data": "data"},
        }
    }
    steps = model["workflows"]["serve"]["steps"]
    # This confirmation never governs a software PR. It authorises the
    # *sender* to open a new request after an independently observed failure.
    (first,) = steps
    first["name"] = "发出原请求，仅在隔离复现13组缺失且核对原回报后确认退修"
    first["approval"] = "human"
    ident = {"step": first["id"], "pointer": "/delegation_id"}
    steps.extend(
        [
            {
                "id": "inspect",
                "name": "核对原报告",
                "after": ["delegate"],
                "operation": "track",
                "output": "previous",
                "arguments": {"delegation_id": ident},
            },
            {
                "id": "relate",
                "name": "绑定原退修依据",
                "after": ["inspect"],
                "worker": "relate",
                "output": "repair",
                "arguments": {
                    "data": {"input": "request", "pointer": "/data"},
                    "id": ident,
                    **{
                        key: {"step": "inspect", "pointer": "/" + key}
                        for key in model["deliveries"]["previous"]["fields"]
                    },
                },
            },
            {
                "id": "resubmit",
                "name": "提交同一请求的下一版",
                "after": ["relate"],
                "operation": "call",
                "output": "receipt",
                "arguments": {
                    **issue["arguments"],
                    "revision": {"literal": 3},
                    "data": {"step": "relate", "pointer": "/data"},
                },
            },
        ]
    )
    return model


def build(sender):
    sdk = Path(os.environ["P5_SDK"]).resolve()
    trial.delegation.SDK = sdk
    domain = trial.DOMAIN
    raw = sender / "reference"
    raw.mkdir(mode=0o700)
    trial.delegation.build(
        raw, domain, True, nested=True, entry=trial.ENTRY, revision=2
    )
    spec = sender / (domain + ".json")
    write(spec, append_repair(load(raw / spec.name)))
    archive = sender / (domain + ".zip")

    def cli(*args):
        subprocess.run(
            ["node", sdk / "cli/devdesk-domain.mjs", *args],
            cwd=sender,
            env={
                "PATH": os.environ["PATH"],
                "DEVDESK_PYTHON": sys.executable,
                "HOME": str(sender),
            },
            check=True,
        )

    cli("compile-model", spec, "--out", domain)
    with (sender / domain / "runtime/worker.mjs").open("a") as worker:
        worker.write(
            """
handlers["engineering-sender.relate"] = input => {
  if (input.status !== "reported" || input.request_key !== "handoff-v1"
      || input.request_revision !== 2 || input.data.request_revision !== 2
      || !/^[a-f0-9]{64}$/.test(input.id)
      || !/^[a-f0-9]{64}$/.test(input.report_digest) || input.data.repair_of) {
    throw new Error("退修须核对原回报与原请求版本");
  }
  return {data: {...input.data, request_revision: 3,
    repair_of: {delegation_id: input.id, report_digest: input.report_digest,
                defect: "DEFECT"}}};
};
""".replace("DEFECT", DEFECT)
        )
    cli("build", domain, "--out", archive)
    return base64.b64encode(archive.read_bytes()).decode()
