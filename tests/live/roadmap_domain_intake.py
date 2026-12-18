"""Interview the stock domain analyst on an empty-domain Host and retain rule diagnostics."""
import argparse
import base64
import hashlib
import json
from pathlib import Path
import sys
import time
from uuid import uuid4

from client import Client
from delivery_target import install_probe_auth, stop_probe_host

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/performance"))
from workbench_release import sha256, start


def save(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--auth", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--brief", type=Path, required=True)
    parser.add_argument("--resume", action="store_true")
    parser.add_argument("--cohort", type=Path, help="Frozen formal case manifest; omit for calibration")
    parser.add_argument("--domain-archive", type=Path,
                        help="Admit the analyst-generated package before confirming its adoption in a new project")
    parser.add_argument("--repair", type=int, choices=range(4), default=0,
                        help="Return actual compiler diagnostics to the same analyst, at most three times")
    args = parser.parse_args()
    out = args.out.resolve()
    assert out.exists() == args.resume
    out.mkdir(parents=True, exist_ok=args.resume)
    context_path = out / "context.json"
    context = json.loads(context_path.read_text()) if context_path.exists() else {}
    cohort = json.loads(args.cohort.read_text()) if args.cohort else None
    if cohort:
        assert cohort["created_at_ms"] < int(time.time() * 1000)
        assert cohort["expected_cases_per_business"] == 10 and cohort["holdout_per_business"] == 3
    if context:
        assert context["host_sha256"] == sha256(args.host)
    launch = out / f"launch-{time.time_ns()}"
    launch.mkdir()
    child, origin = start(args.host.resolve(), out / "data", None, launch)
    cleanup = None
    try:
        cleanup = install_probe_auth(out / "data", args.auth.resolve())
        client = Client(origin)
        active = client.rpc("query.domain.active")
        if args.domain_archive:
            archive = args.domain_archive.read_bytes()
            digest = hashlib.sha256(archive).hexdigest()
            if active["active"] is None:
                params = {"archive": base64.b64encode(archive).decode()}
                review = client.rpc("domain.review", params)
                installed = client.rpc("domain.install", {**params, "approved_review_digest": review["review_digest"]})
                active = client.rpc("domain.activate", {"digest": installed["digest"], "epoch": active["epoch"]})
                save(out / "package-admission.json", {"review": review, "installed": installed, "active": active})
            assert active["active"]["digest"] == digest
            client.domain_epoch = active["epoch"]
        else:
            assert active["active"] is None
        client.rpc("runtime.prepare", {"provider": "codex"})
        if not context:
            project = (client.rpc("domain.project.create", {"epoch": active["epoch"], "command_id": uuid4().hex,
                       "title": "Roadmap real business adoption"})["id"] if args.domain_archive else
                       client.command("project.create", payload={"title": "Roadmap business intake"})["id"])
            context = {"project": project, "host_sha256": sha256(args.host),
                       "agent": "builtin-devdesk-agent-domain-analyst:1", "domain_installed": args.domain_archive is not None,
                       "formal": cohort is not None,
                       "cohort_sha256": sha256(args.cohort) if args.cohort else None}
            if args.domain_archive:
                context.update(domain_epoch=active["epoch"], domain_digest=digest, defaults=active["defaults"])
            save(context_path, context)
        client.project = context["project"]
        assert context.get("cohort_sha256") == (sha256(args.cohort) if args.cohort else None)
        if "session" not in context:
            for attempt in range(4):
                revision = client.rpc("query.workspace")["active_project"]["revision"]
                try:
                    context["session"] = client.command("session.open", context["project"], revision, {
                        "agent": context["agent"], "force_new": True})["id"]
                    break
                except RuntimeError as error:
                    if attempt == 3 or not any(code in str(error) for code in (": revision_conflict:", ": resource_conflict:")):
                        raise
                    time.sleep(.1)
            save(context_path, context)
        text = args.brief.read_text()
        digest = hashlib.sha256(text.encode()).hexdigest()
        admission_path = out / (digest + "-admission.json")
        snapshot = lambda: client.rpc("query.session", {"id": context["session"], "limit": 200})
        if admission_path.exists():
            admission = json.loads(admission_path.read_text())
        else:
            before = snapshot()
            command = {"command_id": uuid4().hex, "target": context["session"],
                       "expected_revision": before["session"]["revision"],
                       "payload": {"client_message_id": uuid4().hex, "input": text}}
            save(out / (digest + "-input.json"), command)
            admission = client.rpc("conversation.send", command)
            save(admission_path, admission)
        deadline = time.monotonic() + 360
        while time.monotonic() < deadline:
            view = snapshot()
            turn = next(turn for turn in view["turns"] if turn["id"] == admission["id"])
            if turn["status"] in ("completed", "failed", "cancelled", "needs_reconciliation"):
                break
            time.sleep(1)
        else:
            raise TimeoutError("Domain interview did not settle")
        save(out / (digest + "-session.json"), view)
        assert turn["status"] == "completed", turn
        for repair in range(args.repair + 1):
            try:
                rules = client.rpc("query.discussion_rules", {"id": context["session"]})
                break
            except RuntimeError as error:
                diagnostic = str(error)
                save(out / f"diagnostic-{time.time_ns()}.json", {"error": diagnostic, "attempt": repair})
                if repair == args.repair:
                    raise
                prompt = ("平台规则校验返回以下实际诊断。请在原会话中自行修正草稿结构，保留原业务语义、"
                          "稳定规则标识和逐字引用的原材料来源。不要猜测授权或替换原始材料。输出完整修正版规则。\n" + diagnostic)
                state = snapshot()
                correction = client.command("conversation.send", context["session"], state["session"]["revision"],
                                            {"client_message_id": uuid4().hex, "input": prompt})
                save(out / f"repair-{repair}-admission.json", correction)
                deadline = time.monotonic() + 360
                while time.monotonic() < deadline:
                    state = snapshot()
                    turn = next(turn for turn in state["turns"] if turn["id"] == correction["id"])
                    if turn["status"] in ("completed", "failed", "cancelled", "needs_reconciliation"):
                        break
                    time.sleep(1)
                else:
                    raise TimeoutError("Analyst diagnostic repair did not settle")
                save(out / f"repair-{repair}-session.json", state)
                assert turn["status"] == "completed", turn
        save(out / (digest + "-rules.json"), rules)
        save(out / "latest-rules.json", rules)
        print(json.dumps({"project": context["project"], "session": context["session"], "turn": admission["id"],
                          "digest": rules["digest"], "rules": rules["basis"]["rules"]}, ensure_ascii=False), flush=True)
    finally:
        stop_probe_host(child, cleanup)


if __name__ == "__main__":
    main()
