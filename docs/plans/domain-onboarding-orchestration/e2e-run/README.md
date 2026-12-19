# 打桩日报端到端验收：记录索引

计划目录只保留 Markdown。脚本、输入图、各轮申请和证据文件在 [`tests/e2e/pile_driving/`](../../../../tests/e2e/pile_driving/)（2026-12-19 从本目录迁出）。验收过程与结论见 [E2E-PILE-DRIVING-REPORT.md](../E2E-PILE-DRIVING-REPORT.md)，计划见 [E2E-PILE-DRIVING-PLAN.md](../E2E-PILE-DRIVING-PLAN.md)。

本目录内容：

- [findings.md](findings.md)、[findings-snapshot.md](findings-snapshot.md)：早期逐条发现记录。
- [state-snapshot.md](state-snapshot.md)：第 18 轮结束时的票据、收件、主干头与取消中请求的状态。

脚本使用前提：按 `target/e2e/`（被 git 忽略）为工作目录编写，读写 `projects.json`、`request.json`、`logs/`、`inputs/`，使用前整目录复制到 `target/e2e/`。`rpc.py` 通过 `~/.devdesk-host-auth/<port>.token` 读取 Host 令牌；签署私钥只在 `~/.devdesk-e2e/publisher.ed25519.pem`。

`tests/e2e/pile_driving/` 的内容：`rpc.py`（JSON-RPC 客户端，自动补 `domain_epoch`）；`create_projects.py`、`install_packages.py`、`configure_projects.py`、`rebind_sw.py`（建项目、装包、配置岗位绑定、重绑服务依赖）；`submit.py`、`request.json`（提交申请）；`respond.py`、`authorize.py`、`confirm_step.py`（代答复与批准）；`orch.py`、`orch_sw.py`、`retry_*.py`、`steps.py`、`swsteps.py`、`plan.py`（接管、恢复、查看）；`watch.py`、`swwatch.py`、`wait.sh`（状态轮询）；`restart_host.sh`；`inputs/pile-record-SB07-19.png`（业务输入）；`logs/request-run*.json`（第 1–17 轮申请）；`evidence/`（发布策略 `github-publication-policy.json`、软件项目仓库镜像 `software-repo-mirror.bundle`、去重后的 Host 日志）。

没有备份：构建出的 ZIP（可由 `plugins/*/build.py` 重新生成）、完整 Host 日志、旧 `data-e2e` 里的 SQLite 与会话记录（目录已删除，第 18 轮无法恢复）。
