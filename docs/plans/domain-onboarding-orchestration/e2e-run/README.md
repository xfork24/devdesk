# 打桩日报端到端验收：脚本与记录备份

从 `target/e2e/`（被 `.gitignore` 忽略）备份而来，备份时间 2026-12-19 约 22:00。验收过程与结论见上级目录的 [E2E-PILE-DRIVING-REPORT.md](../E2E-PILE-DRIVING-REPORT.md)，计划见 [E2E-PILE-DRIVING-PLAN.md](../E2E-PILE-DRIVING-PLAN.md)。

## 使用前提

- 脚本按 `target/e2e/` 为工作目录编写（读写 `projects.json`、`request.json`、`logs/`、`inputs/`）。要使用，先复制回 `target/e2e/`，不要直接在本目录运行。
- `rpc.py` 通过 `~/.devdesk-host-auth/<port>.token` 读取 Host 令牌，文件里没有任何密钥。Host：`./data-e2e`，端口 4318。
- 签署私钥只在 `~/.devdesk-e2e/publisher.ed25519.pem`，不在仓库里。

## 内容

| 文件 | 用途 |
|---|---|
| `rpc.py` | JSON-RPC 客户端，自动补 `domain_epoch` |
| `create_projects.py`、`install_packages.py`、`configure_projects.py`、`rebind_sw.py` | 建项目、装包、配置 Agent 绑定、重绑服务依赖 |
| `submit.py`、`request.json`、`root.json`、`projects.json` | 提交申请（业务文字加图片）与当前轮次的标识 |
| `respond.py`、`authorize.py`、`authorize_probe.py`、`confirm_step.py` | 代用户答复访谈、批准 H1 和研发授权、确认步骤 |
| `orch.py`、`orch_sw.py`、`retry_step.py`、`retry_sw.py`、`steps.py`、`swsteps.py`、`plan.py` | 控制器接管与恢复、步骤查看与重试、计划查看 |
| `watch.py`、`swwatch.py`、`wait.sh` | 接入侧和软件侧状态轮询，输出到 `logs/` |
| `restart_host.sh` | 重启 Host |
| `usage-index.handedit.patch` | 手工修改 `usage-index.json` 的补丁记录（现已改用 `usage-index.mjs --write` 生成） |
| `findings.md`、`logs/findings-snapshot.md` | 逐条发现记录 |
| `logs/watch.log`、`logs/swwatch.log`、`logs/watch2.log` | 接入侧和软件侧的状态时间线（第 17、18 轮在末尾） |
| `logs/request-run*.json` | 第 1–17 轮提交的申请 |
| `inputs/pile-record-SB07-19.png` | 业务输入：手写 RC 打桩记录，最终贯入深度 33.5m |

## evidence/（删除 data-e2e 前补充）

| 文件 | 内容 |
|---|---|
| `github-publication-policy.json` | 重建数据目录时要写回 `data-e2e/core/` 的 GitHub 发布策略 |
| `software-repo-mirror.bundle` | 软件项目本地仓库镜像（`git bundle --all`，约 100 KB），含各轮 agent 产出的提交；`git clone software-repo-mirror.bundle` 可还原 |
| `host-4318.log.nospam.gz` | Host 日志，去掉 45.5 万行重复的 `service scheduler: blocked` |
| `state-snapshot.md` | 第 18 轮结束时的票据、收件、主干头与取消中请求的状态 |
| `pkg-do.log`、`pkg-sd.log` | 两个包的构建日志 |

## 没有备份的内容

- `pkg/*.zip`：可用 `plugins/*/build.py` 加 `devdesk-domain.mjs sign` 重新生成。
- 完整的 `logs/host-4318.log`（12 MB，精简版在 `evidence/`）和 cargo 构建日志。
- `data-e2e` 里的 SQLite 数据、各岗位会话记录、`credentials/` 和 `sessions-4318.json`（含令牌摘要）：删除后第 18 轮无法再恢复，会话记录也无法回看。
- 第 9–18 轮的 PNG 副本：与原图只差一个用于区分轮次的 tEXt 标记。
