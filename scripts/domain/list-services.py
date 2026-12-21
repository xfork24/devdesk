#!/usr/bin/env python3
"""List every domain service a running DevDesk Host offers.

For each enabled domain: the active package version, each of its services (internal or
external, delivery modes, declared dependencies, delegation entry, operations) and the
projects bound to that package (marking the release pilot and projects still on an older
package digest). Read-only; it signs in as the local operator with the Host's key file.

    python3 scripts/domain/list-services.py [--port 4317] [--json] [--internal | --external]
                                             [--domain <id>] [--deps]

The key file is ~/.devdesk-host-auth/<port>.token, written by the Host on start-up.
Needs a Host that serves `query.domain.services`.
"""

import argparse
import http.cookiejar
import json
import sys
import urllib.error
import urllib.request
from pathlib import Path


class HostError(RuntimeError):
    pass


def connect(port: int):
    base = f"http://127.0.0.1:{port}"
    key_file = Path.home() / ".devdesk-host-auth" / f"{port}.token"
    if not key_file.is_file():
        raise HostError(f"找不到本机连接密钥 {key_file}：Host 是否在端口 {port} 上运行？")
    opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))

    def post(path: str, body: dict) -> dict:
        request = urllib.request.Request(
            base + path,
            data=json.dumps(body).encode(),
            headers={"Content-Type": "application/json", "Origin": base},
        )
        try:
            with opener.open(request, timeout=60) as response:
                return json.loads(response.read() or b"{}")
        except urllib.error.HTTPError as error:
            raise HostError(f"HTTP {error.code} {path}") from None
        except urllib.error.URLError as error:
            raise HostError(f"无法连接 {base}：{error.reason}") from None

    post("/session", {"access_token": key_file.read_text().strip()})

    def call(method: str, params: dict) -> dict:
        reply = post("/rpc", {"jsonrpc": "2.0", "id": 1, "method": method, "params": params})
        if "error" in reply:
            error = reply["error"]
            code = (error.get("data") or {}).get("code") or error.get("code")
            if code in ("method_not_found", -32601):
                raise HostError("这个 Host 还不支持 query.domain.services，请先更新 Host")
            raise HostError(f"{method}: {code} {error.get('message', '')}")
        return reply["result"]

    return call


def select(overview: dict, args) -> list:
    domains = []
    for domain in overview["domains"]:
        if args.domain and domain["domain"] != args.domain:
            continue
        services = [
            s
            for s in domain["services"]
            if not (args.internal and not s["internal"]) and not (args.external and s["internal"])
        ]
        domains.append({**domain, "services": services})
    return domains


def dependency_text(dependency: dict) -> str:
    text = f'{dependency["service"]} v{dependency["version"]}'
    if dependency.get("workflows"):
        text += f' （限 {", ".join(dependency["workflows"])}）'
    return text


def render(domains: list, show_deps: bool) -> str:
    lines = []
    for domain in domains:
        package = domain["package"]
        flags = " · 主领域" if domain["primary"] else ""
        lines.append(f'== {domain["domain"]}  包 {package["id"]} {package["version"]}  ({package["digest"][:12]}){flags}')
        release = domain.get("release")
        if release:
            pilot = release.get("pilot") or "无"
            lines.append(f'   发布闸：{release["release"][:12]}  试点项目 {pilot}')
        if domain["projects"]:
            for project in domain["projects"]:
                marks = []
                if project.get("pilot"):
                    marks.append("试点")
                if not project.get("current"):
                    marks.append(f'仍在旧包 {project["digest"][:12]}')
                title = project.get("title") or "（未命名）"
                suffix = f'  [{", ".join(marks)}]' if marks else ""
                lines.append(f'   项目 {project["project_id"]}  {title}{suffix}')
        else:
            lines.append("   项目：无")
        if not domain["services"]:
            lines.append("   服务：无")
        for service in domain["services"]:
            kind = "内部" if service["internal"] else "外部"
            extra = []
            if service.get("catalog"):
                extra.append("可派发跨领域")
            if service.get("delegation_entry"):
                extra.append(f'委托入口 {service["delegation_entry"]}')
            modes = "/".join(service.get("modes") or []) or "-"
            title = service.get("title") or ""
            tail = f'  [{"; ".join(extra)}]' if extra else ""
            lines.append(f'   {kind}  {service["id"]} v{service["version"]}  {title}  模式 {modes}{tail}')
            if service.get("operations"):
                lines.append(f'         操作：{", ".join(service["operations"])}')
            if show_deps and service.get("dependencies"):
                for dependency in service["dependencies"]:
                    lines.append(f"         依赖 → {dependency_text(dependency)}")
        lines.append("")
    total = sum(len(d["services"]) for d in domains)
    internal = sum(1 for d in domains for s in d["services"] if s["internal"])
    lines.append(f"共 {len(domains)} 个领域，{total} 个服务（内部 {internal}，外部 {total - internal}）")
    return "\n".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--port", type=int, default=4317, help="Host 端口（默认 4317）")
    parser.add_argument("--domain", help="只看这个领域")
    which = parser.add_mutually_exclusive_group()
    which.add_argument("--internal", action="store_true", help="只列内部服务")
    which.add_argument("--external", action="store_true", help="只列外部服务")
    parser.add_argument("--deps", action="store_true", help="同时列出每个服务声明的依赖")
    parser.add_argument("--json", action="store_true", help="输出 JSON")
    args = parser.parse_args()
    try:
        overview = connect(args.port)("query.domain.services", {})
    except HostError as error:
        print(f"list-services: {error}", file=sys.stderr)
        return 1
    domains = select(overview, args)
    if args.json:
        print(json.dumps({"domains": domains}, ensure_ascii=False, indent=2))
    else:
        print(render(domains, args.deps))
    return 0


if __name__ == "__main__":
    sys.exit(main())
