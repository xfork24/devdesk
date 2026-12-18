# 受管发布技术验收

[本轮计划](PLAN.md) · [验收范围](ACCEPTANCE.md) · [执行记录](EXECUTION.md)

2026-12-16，11 个隔离技术场景通过。使用同一份 Release Host、SDK 和 Web Core 0.6.0。运行中的 Host 与发行包解压后的二进制 SHA-256 均为 `7ab966700b30b62fd95cdcb4313788c197525ed31822e114216d030815663fb6`。候选清单见本地 `target/domain-onboarding/service-round-20261216/manifest.txt`，下表证据均相对于其同级的 `managed/` 目录。完整标识、签署编号和状态序列见 `summary.json` 及各场景回执。

纯服务试点使用隔离的合成流程，调用真实 `package.prepare` v2 和三次 `workflow.step.confirm`，按 SDK 直接装配服务。外部调用使用限域凭据。技术验证覆盖发布子系统。接入岗位独立审查、外站业务签署和受托研发合入按 [A、B、D 的单独标准](ACCEPTANCE.md)判定。

| 场景 | 观察结果 | 本轮证据 |
|---|---|---|
| 无 UI 新建、增设、修改 | 三版签名包共 12 个正例、反例、留验及回归请求符合预期。拒绝过期基线。切换和两级回退经历 5 个递增代次 | `service/trials.json` |
| 直接装配与正式交接 | 试点拒绝其他用户和第二个请求键。原键重试返回原请求。读取结果后仍等取件，下载摘要匹配且试点用户重新发现后完成交接，其他获权用户随后调用成功 | `direct/{first,receipt,handed_over,public}.json` |
| 首单前后重启 | 分别在下载前、正式目录发现前强制停止临时 Host。重启后保持原签署和原首单，其他用户不能代为确认 | `restart-pilot/{awaiting_discovery,handed_over}.json` |
| 首单输入不符 | 即使订单本身成功，签署预期不符也触发已授权回退 | `wrong-order/rolled_back.json` |
| 外部取消首单 | 请求进入 cancelled，发布自动回退，保留项目 | `cancelled/{first,rolled_back}.json` |
| 未授权自动回退 | 先阻止开放，显式批准回退后恢复 | `manual/{blocked,rolled_back}.json` |
| 原发布阶段恢复 | 六个边界强制重启，沿用原发布记录完成回退和命令重放 | `restart.log` |
| 修改与签署竞态 | 本次更改先提交，旧签署返回 revision_conflict。H1 恢复后选择了重新构建的候选 | `races/{race,pilot}.json` |
| 原日报首单 | 独立留验核对 21 格，重启后浏览器下载工作簿，与预期行和交接摘要一致 | `pass.log`、`pilot-pass/rendered.xlsx`、`handed-over.json` |
| 原日报错误留验 | E3 错值阻断 H2 的直接、延后和请求确认 | `mismatch.log` |
| 撤签 | 撤销上游决定阻断后续签署。试点撤签后重启不能恢复上线，显式回退成功 | `withdraw.log` |

直装发布编号以 `66b60e27bc66` 开头，首单为 `5c891d32-867e-4bed-9d86-78ba23af1b14`，取件 SHA-256 为 `4b82bc603f05411f7ed5ee0131a78de126964e0acc03f8a5b8129828cb079692`。首次运行未传入本机 Docker 端点，另有两次临时夹具输入绑定不完整。修正环境和夹具后复跑通过，原始记录保留在 `service.initial-docker.log`、`direct.003040.log`、`direct.003045.log`。

## 复现

从仓库根目录运行。将 `HOST` 设为候选二进制路径，`WEB` 和 `DEVDESK_SDK` 分别设为解压后的 Web Core 和 SDK 绝对目录。使用项目 Python 虚拟环境、Node、可访问的本地 Docker 和已安装的 Playwright Chromium。竞态用例另需 Rust 的 `wasm32-unknown-unknown` 目标和离线构建依赖。脚本只启动自己的临时 Host，自动生成测试签名密钥。

```bash
set -eu
test -x "$HOST"
test -f "$WEB/index.html"
test -f "$DEVDESK_SDK/cli/devdesk-domain.mjs"
export DEVDESK_SDK DEVDESK_PYTHON="$PWD/.venv/bin/python"
export DOCKER_HOST="$(docker context inspect --format '{{.Endpoints.docker.Host}}')"
mkdir -p target
out="$(mktemp -d "$PWD/target/managed.XXXXXX")"
echo "$out"
run_release_probe() {
    driver="$1"
    log="$2"
    shift 2
    "$DEVDESK_PYTHON" -u "tests/entrypoints/$driver.py" --host "$HOST" "$@" >"$out/$log.log" 2>&1
}
run_release_probe domain_service_release service --out "$out/service"
run_release_probe release_service pilot --out "$out"
run_release_probe release_restart restart --sdk "$DEVDESK_SDK"
run_release_probe release_races races --out "$out/races"
run_release_probe release_smoke pass --web "$WEB" --holdout pass --out "$out/report"
run_release_probe release_smoke mismatch --web "$WEB" --holdout mismatch
run_release_probe release_smoke withdraw --withdraw
```

[纯服务试点](../../../tests/entrypoints/release_service.py)默认执行五个场景。可重复传入 `--case` 选择 `direct`、`restart-pilot`、`wrong-order`、`manual`、`cancelled`。每个用例要求目标子目录尚未创建。复跑时[原日报入口](../../../tests/entrypoints/release_smoke.py)将工作簿和交接记录保存在 `report/pilot/` 和 `report/handed-over.json`。

本轮实跑使用隔离目录中的原始驱动。归整入口后只做了格式、命令参数、夹具构建和移位核对。五组已留存候选的签署输入及三个处理器输出均与原驱动一致，未重复运行全链。
