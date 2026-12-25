#!/usr/bin/env python3
"""Ask the improvement model to judge replayed findings, exactly as the Host would.

Input is what `improvement_findings` wrote with DEVDESK_RSI_FINDINGS or DEVDESK_RSI_SAMPLES:
each finding with the evidence bundle the Host builds. The skill, the task and the output
contract are read from the kernel catalog, so the prompt cannot drift from the product. The
judgements are written back next to the findings, for `scripts/check/rsi_score.py`.

Uses the Codex CLI signed in on this machine. Costs model quota; nothing runs it by default.
"""
import argparse
import concurrent.futures
import json
import re
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
KERNEL = ROOT / "kernel/core"


def newest(folder: str, identity: str) -> dict:
    files = [json.loads(p.read_text()) for p in (KERNEL / folder).glob(f"{identity}-v*.json")]
    return max(files, key=lambda source: source["revision"])


def strings(value) -> str:
    if isinstance(value, str):
        return value + "\n"
    if isinstance(value, dict):
        value = value.values()
    return "".join(map(strings, value)) if hasattr(value, "__iter__") else ""


def structured(schema):
    """The part of the contract the provider's structured output accepts."""
    if isinstance(schema, dict):
        return {k: structured(v) for k, v in schema.items() if k not in ("minLength", "maxLength")}
    return [structured(v) for v in schema] if isinstance(schema, list) else schema


def squeeze(text: str) -> str:
    return re.sub(r"\s+", "", text)


def cited(bundle: dict, citation: dict) -> bool:
    items = [*bundle["evidence"], *bundle.get("rules", []), *bundle["related"],
             bundle.get("step"), bundle.get("tool"), bundle.get("session")]
    named = [i for i in items if i and citation["source"] in (i.get("source"), i.get("record"))]
    quote = squeeze(citation["quote"])
    texts = (text for item in named for text in (strings(item), json.dumps(item, ensure_ascii=False)))
    return any(quote in squeeze(text) for text in texts)


def judge(finding: dict, prompt: str, schema: dict, model: str, effort: str) -> dict:
    request = {**finding["bundle"], "request_id": finding["key"], "evidence_digest": finding["key"]}
    with tempfile.TemporaryDirectory(prefix="rsi-diagnosis-") as folder:
        work = Path(folder)
        (work / "schema.json").write_text(json.dumps(schema))
        command = [
            "codex", "exec", "--skip-git-repo-check", "--ephemeral", "--sandbox", "read-only",
            "--model", model, "-c", f'model_reasoning_effort="{effort}"', "--cd", folder,
            "--output-schema", str(work / "schema.json"), "-o", str(work / "reply.json"), "-",
        ]
        text = f"{prompt}\n\n# request\n\n{json.dumps(request, ensure_ascii=False)}"
        run = subprocess.run(command, input=text, capture_output=True, text=True, timeout=900)
        if run.returncode or not (work / "reply.json").exists():
            return {**finding, "error": (run.stderr or run.stdout)[-400:]}
        report = json.loads((work / "reply.json").read_text())
    wrong = [c for c in report["citations"] if not cited(finding["bundle"], c)]
    if report["category"] == "unknown" and report["disposition"] == "none":
        return {**finding, "report": report, "error": "an undecided finding cannot be put aside"}
    if report["evidence_digest"] != finding["key"] or wrong:
        return {**finding, "report": report, "error": f"citations not found: {wrong}"}
    return {**finding, **{k: report[k] for k in ("category", "cause", "disposition", "proposal")}, "report": report}


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("findings", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--question", action="append", help="only these questions")
    parser.add_argument("--jobs", type=int, default=6)
    args = parser.parse_args()
    model = newest("models", "builtin-model-gpt-6-3-astra-high")["data"]
    contract = newest("deliveries", "builtin-devdesk-delivery-finding-judgement")["data"]
    skill = newest("skills", "builtin-skill-finding-diagnosis")["data"]["body"]
    prompt = f"{skill}\n\n只输出 report 对象本身。没有配置读取工具，只依据下面的 request 判断。"
    rows = json.loads(args.findings.read_text())
    todo = [r for r in rows if r["status"] == "observing" and (not args.question or r.get("question") in args.question)]
    with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
        done = {
            row["key"]: row
            for row in pool.map(
                lambda f: judge(f, prompt, structured(contract["content_schema"]), model["model"], model["parameters"]["reasoning_effort"]), todo
            )
        }
    args.output.write_text(json.dumps([done.get(r["key"], r) for r in rows], ensure_ascii=False, indent=1))
    for row in done.values():
        print(row.get("question", "-"), row["signal"], row.get("category"), row.get("disposition"),
              row.get("cause") or row.get("error"), sep=" | ")


if __name__ == "__main__":
    main()
