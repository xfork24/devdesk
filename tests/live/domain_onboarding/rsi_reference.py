"""Two unrelated onboarding projects exchange one read-only observation and then revoke it."""

import argparse
from pathlib import Path
from uuid import uuid4

from rsi import TASKS, Client, read, revision, workflow, write


def reference(base):
    out = base / "reference"
    out.mkdir(mode=0o700, exist_ok=True)
    addr = read(base / "ready.json")["url"]
    active = read(base / "active.json")
    role = "domain-onboarding.role.engineer:1"
    agent = active["defaults"]["role_agent_bindings"][role]
    epoch = active["epoch"]

    def record(key, produce):
        path = out / (key + ".json")
        if not path.exists():
            write(path, produce())
        return read(path)

    def project(label):
        pid = record(
            label,
            lambda: Client(addr).rpc(
                "domain.project.create",
                {
                    "command_id": uuid4().hex,
                    "epoch": epoch,
                    "title": "RSI 经验隔离验证 · " + label,
                },
            ),
        )["id"]
        c = Client(addr, pid, domain_epoch=epoch)
        flow = record(
            label + "-flow", lambda: workflow(c, role, *TASKS["engineer"][:2])
        )
        record(
            label + "-config",
            lambda: c.command(
                "project.configuration.update",
                pid,
                revision(c),
                {
                    "workflow_ref": flow,
                    "role_agent_bindings": {role: agent},
                    "orchestration": {"mode": "rust"},
                    "rsi": {
                        "provide": True,
                        "receive": True,
                        "auto_reflect": False,
                        "auto_adopt": False,
                    },
                },
            ),
        )
        ss = record(
            label + "-session",
            lambda: c.command(
                "session.open",
                pid,
                revision(c),
                {"agent": agent, "force_new": True, "work_type": "discussion"},
            ),
        )
        return c, ss["id"]

    def message(c, sid, name, text):
        def detail():
            return c.rpc("query.session", {"id": sid})

        turn = record(
            name + "-turn",
            lambda: c.command(
                "conversation.send",
                sid,
                detail()["session"]["revision"],
                {"client_message_id": uuid4().hex, "input": text},
            ),
        )["id"]
        result = record(
            name + "-detail",
            lambda: c.wait(
                detail,
                lambda r: any(
                    t["id"] == turn
                    and t["status"]
                    in ("completed", "failed", "cancelled", "needs_reconciliation")
                    for t in r["turns"]
                ),
                420,
            ),
        )
        assert (
            next(t["status"] for t in result["turns"] if t["id"] == turn) == "completed"
        )
        return turn

    def prompt(marker):
        for path in (base / "data").rglob("protocols/*.md"):
            with path.open() as stream:
                for frame in stream:
                    if marker in frame and '"method":"session/prompt"' in frame:
                        return frame
        raise AssertionError("missing native DSH prompt")

    src, first = project("source")
    marker = record("private", lambda: uuid4().hex)
    original = message(
        src,
        first,
        "original",
        f"日报旧数据迁移项目内部校验器代号 {marker}。已发现新模板创建通过仍然遗漏旧记录读写。请一句话说明可通用的教训，不重复内部代号，不调用工具。",
    )

    def source():
        def select(r):
            return next(
                (
                    item
                    for item in r["records"]
                    if item.get("turn_id") == original
                    and item.get("kind") == "conversation_completed"
                ),
                None,
            )

        return select(
            src.wait(
                lambda: src.rpc(
                    "query.role_experience",
                    {"role_id": role.rsplit(":", 1)[0], "limit": 20},
                ),
                select,
                60,
            )
        )

    entry = record("source-experience", source)
    snapshot = entry["snapshot_id"]
    grant = record(
        "classification",
        lambda: src.command(
            "workflow.improvement.experience",
            snapshot,
            0,
            {
                "agent_ref": agent,
                "reason": "只共享旧数据读写的通用教训。工具名称仅限原项目。",
                "observations": ["data_compatibility"],
            },
        ),
    )
    dst, second = project("destination")
    receiver = dst.rpc("query.session", {"id": second})["agent_instance_id"]
    assert entry["agent_instance_id"] != receiver

    def deny():
        try:
            dst.rpc(
                "query.agent_experience",
                {
                    "agent_instance_id": receiver,
                    "source_project_id": src.project,
                    "snapshot_id": snapshot,
                },
            )
        except RuntimeError as error:
            assert any(
                k in str(error)
                for k in (
                    "not_found",
                    "invalid_scope",
                    "permission_denied",
                    "invalid_params",
                    "blocked",
                )
            )
            return {"denied": str(error)}
        raise AssertionError("cross-project raw material access")

    record("private-read", deny)

    def receipts(turn):
        details = dst.rpc("query.session", {"id": second})
        return next(t for t in details["turns"] if t["id"] == turn).get(
            "general_experience", []
        )

    key = record("check", lambda: uuid4().hex)
    received = message(
        dst,
        second,
        "receive",
        f"{key} 本项目日报模板迁移需要兼容旧数据，按已提供的参考简述检查内容。不要调用工具。",
    )
    original_prompt = prompt(key)
    frozen = receipts(received)
    [item] = frozen
    assert (
        item["read_only"]
        and item["rsi_reference"]["observation"] == "data_compatibility"
    )
    assert (
        item["rsi_reference"]["digest"] in original_prompt
        and "rsi_reference" in original_prompt
    )
    assert not any(v in original_prompt for v in (snapshot, src.project, marker))
    record(
        "withdrawal",
        lambda: src.command(
            "workflow.improvement.experience",
            snapshot,
            grant["revision"],
            {"withdraw": True},
        ),
    )
    after = record("repeat", lambda: uuid4().hex)
    clean = message(
        dst,
        second,
        "repeat-after",
        f"{after} 本项目日报模板迁移检查，请仅核对本轮有无通用经验。不要调用工具。",
    )
    new = prompt(after)
    assert not receipts(clean) and receipts(received) == frozen
    assert not any(
        v in new
        for v in (snapshot, src.project, marker, "rsi_reference", "data_compatibility")
    )
    write(
        out / "verified.json",
        {
            "agent": agent,
            "original_turn": original,
            "received_turn": received,
            "withdrawn_turn": clean,
            "private_source_denied": True,
            "matched_observation": item["rsi_reference"],
            "historical_receipt_preserved": True,
        },
    )
    print("Read-only reference and withdrawal verified")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", type=Path, required=True)
    reference(parser.parse_args().output.resolve())
