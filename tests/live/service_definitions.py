#!/usr/bin/env python3
"""What a running Host says about capabilities and services, against the files they come from. Read-only.

    python tests/live/service_definitions.py --port 4317 [--out REPORT.json]"""
import argparse
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/live"))
from client import Client  # noqa: E402

DOMAINS = ("software-development", "domain-onboarding")
SAME = ("title", "description", "modes", "max_files", "min_files", "delegation_kind", "output_schema", "input_schema")


def plain(value):
    """Schemas with the notations the Host may rewrite on install brought to one form."""
    if isinstance(value, dict):
        return {key: plain(item) for key, item in sorted(value.items())}
    if isinstance(value, list):
        items = [plain(item) for item in value]
        return sorted(items) if all(isinstance(item, str) for item in items) else items
    return value


def services(overview):
    seen = {}
    for domain in overview["domains"]:
        for service in domain["services"]:
            seen[service["id"], service["version"]] = service
    rows = []
    for path in sorted(ROOT.glob("plugins/*/services/*/service.json")):
        stated = json.loads(path.read_text())
        name = f"{stated['id']}@{stated['version']}"
        found = seen.pop((stated["id"], stated["version"]), None)
        if found is None:
            rows.append({"service": name, "differences": ["Host 没有这个服务"]})
            continue
        contract = found["contract"]
        wrong = [f"{key}：文件 {json.dumps(stated[key], ensure_ascii=False)[:200]}，Host {json.dumps(contract.get(key), ensure_ascii=False)[:200]}"
                 for key in SAME if key in stated and plain(stated[key]) != plain(contract.get(key))]
        if bool(stated.get("internal")) != found["internal"]:
            wrong.append("internal 不同")
        wanted = {f"{item['service']}@{item['version']}" for item in stated.get("dependencies", [])}
        given = {f"{item['service']}@{item['version']}" for item in found["dependencies"]}
        if wanted != given:
            wrong.append(f"dependencies：文件 {sorted(wanted)}，Host {sorted(given)}")
        rows.append({"service": name, "internal": found["internal"], "modes": found["modes"], "dependencies": sorted(given), "differences": wrong})
    rows += [{"service": f"{name}@{version}", "differences": ["没有对应的 service.json"]}
             for (name, version), service in seen.items() if name.rsplit(".", 1)[0] in DOMAINS]
    return rows


def capabilities(client):
    """The Host's catalogue, its protocol answer and the catalogue the SDK ships name the same capabilities."""
    page = client.rpc("query.domain.l1_catalog")
    shipped = json.loads((ROOT / "sdk/domain/catalog.json").read_text())
    with client.http.open(client.url + "/capabilities?detail=1", timeout=30) as reply:
        protocol = json.load(reply)
    def groups(value):
        return {f"{item['id']}/{item['version']}": sorted(item["handlers"]) for item in value}
    views = {"l1_catalog": groups(page["extensions"]), "sdk": groups(shipped["extensions"]), "capabilities": groups(protocol["extensions"])}
    materials = page["materials"]
    listed = sorted({name for service in materials["services"] for name in service["operations"]})
    tool = json.loads((ROOT / "kernel/core/tools/builtin-tool-material-process-v6.json").read_text())
    offered = sorted(tool["data"]["input_schema"]["properties"]["operation"]["enum"])
    wrong = [f"{name} 与 l1_catalog 不同" for name in ("sdk", "capabilities") if views[name] != views["l1_catalog"]]
    if listed != offered:
        wrong.append(f"材料操作不同：目录多 {sorted(set(listed) - set(offered))}，少 {sorted(set(offered) - set(listed))}")
    if sorted(shipped["rpc"]) != sorted(protocol["rpc"]):
        wrong.append(f"RPC 不同：{sorted(set(shipped['rpc']) ^ set(protocol['rpc']))}")
    return {"extensions": views, "materials": listed, "differences": wrong}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--port", type=int, default=4317)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    client = Client(f"http://127.0.0.1:{args.port}")
    report = {"services": services(client.rpc("query.domain.services")), "capabilities": capabilities(client)}
    if args.out:
        args.out.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
    wrong = 0
    for row in report["services"]:
        wrong += len(row["differences"])
        print("一致" if not row["differences"] else "不同", row["service"], *row["differences"], sep="\n    " if row["differences"] else " ")
    wrong += len(report["capabilities"]["differences"])
    print("能力目录", "一致" if not report["capabilities"]["differences"] else report["capabilities"]["differences"],
          f"{len(report['capabilities']['extensions']['l1_catalog'])} 个扩展，{len(report['capabilities']['materials'])} 项材料操作")
    return int(bool(wrong))


if __name__ == "__main__":
    sys.exit(main())
