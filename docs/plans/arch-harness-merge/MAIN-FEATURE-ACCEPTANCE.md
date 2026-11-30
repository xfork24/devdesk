# 架构与 Harness 的 main 复验

2026-11-30 在 macOS arm64 和 Docker Desktop 上，从 `main@04b3eb30` 复验。`arch-independency@a8455eea`、`harness-integration@e592a327` 与五种 Harness 发布提交 `3a5b1fbb` 均为该提交的祖先。P0–P5 的实施记录见[架构进度](../arch-independency/PROGRESS.md)，双分支初次合入见[执行报告](EXECUTION.md)。

## 修复与架构验证

| 问题 | 修复与验证 |
|---|---|
| CI 只安装根 Web 依赖时，两个领域包的 Vite 构建无法解析 `lucide-react` | 软件开发与电商出库的打包入口从领域 `web/node_modules` 解析依赖。在干净检出中仅有根 Web 依赖时，入口建立相对链接。macOS 与 Linux arm64 容器均从干净检出构建两个完整 ZIP，与同版正式制品逐字节一致。已有领域级依赖也可独立构建。参见[原 domain release](https://github.com/xfork24/devdesk/actions/runs/46328502546)、[原 e2e](https://github.com/xfork24/devdesk/actions/runs/46330949542)。 |
| 领域流程启动时，包默认岗位绑定覆盖了保存的工作和项目配置 | 对领域启动按岗位合并绑定，从当前工作或项目继承的设置优先，包继续提供其余岗位的默认值。正式 Host 的隔离复验观察到需求岗位使用选定的 Pi 路由调用模型接口。 |
| Task 已远端合并并同步，但领域处理器拒绝完成登记 | `workflow.complete` 从已接受的合并回执和原始平台意图恢复完整交付上下文，并用完整输入摘要识别校验结果。升级 Host 后恢复原 Task，再继续 Feature。两个流程均取得原领域验证器的完成决定。 |
| ZCode 首次从源码构建时，Docker 镜像导出超过 20 分钟 | 本地镜像构建上限调整为 40 分钟。先使用原准备意图核对接口确认超时，再从缓存完成官方源码镜像的构建和协议核验。 |
| 实弹探针仍从旧 Feature 创建接口启动，DSH 模型探针引用已退役的角色 | Feature 探针改用 v64 `domain.entity.put` 和 `domain.workflow.start`，锁定领域 epoch、实体修订和工作流版本。DSH 探针为本次连接检查创建角色。 |

以 `node tests/entrypoints/domain_release.mjs` 验证五项制品摘要、SDK 对两个领域的校验和电商出库单独加载、包激活和回滚、100 并发目录请求、强制终止恢复、目录迁移、跨 Host 项目发现和独占写入。软件开发 ZIP 的 SHA-256 为 `f2587ee0fddb83a6a06b791f61b27ba8bdfa6cb23a05a71f1f720eca1932d9ae`，电商出库 ZIP 为 `e076f44404ace1ed9097c8dc349f09f4463e808b08238dd766b421ebef82ddf0`。

`cargo test --workspace --locked` 共 67 个套件，833 项通过、38 项标为忽略。正式 release Host 的浏览器套件 161 项通过，Python live 单测 86 项通过。Clippy、架构与 Web 边界、权限、出厂配置、文档链接和 RPC 入口检查均通过。

## Harness 复验

| Harness | 复验结果 |
|---|---|
| Pi | 正式镜像运行 `tests/entrypoints/pi_harness.py --provider pi`，通过讨论、冻结权限、重启恢复、取消和一个工作流步骤，保留讨论工具、步骤工具及外部 HTTP 工具回执。 |
| OpenCode、mcode | 各在正式 Linux arm64 镜像运行同一 Host 探针，通过讨论、冻结权限、续跑、取消、两步依赖工作流、Host MCP 回执、绑定 HTTP 工具和未绑定工具过滤。 |
| ZCode | Host 按固定官方源码配方完成 `runtime.prepare`。`tests/entrypoints/harness_g0.py` 对该镜像验证了项目配置掩蔽、私有 Hook、宿主 MCP、流式终态、失败、取消、恢复和断网账号凭据回调。 |
| DSH | 正式 Host 通过 `runtime.prepare`，在无凭据 Ollama 路由上核对模型列表、冻结连接，重启后保持会话绑定。另用同一正式镜像启动实际 DSH worker，向受控模型发出一次推理请求并收到完整回复。 |
| Codex | 正式 Host 通过 `runtime.prepare`，并用实际模型执行下述软件开发 Feature。 |

Pi、OpenCode 和 mcode 本轮用真实 CLI 和受控模型夹具。Pi、DSH、OpenCode、mcode、ZCode 同一 Feature 的真实模型证据见[既有跨 Harness 验收](../mixed-harness-workflow/EXECUTION.md#054-与现有项目验收)。

## 完整 Feature 验收

在 `xfork24/devdesk-project-1` 为首页增加一条精确文案的描述元数据。正式 Host 加载软件开发 0.6.0 领域包，由 Codex 项目经理调度 Feature v6 与一个 Task v5。项目回归冻结七个 Node 测试文件。

### 验收专用数据目录

根流程 `3261b33b-7d3f-47cf-6791-1695a2526085` 完成。使用用户委托的人工身份审核需求、设计、任务计划和确切合入候选，四项均通过原流程门禁。Task 的同一份独立断言在基线缺少元数据时失败，在实现上通过。审计逐项核对 Task 与 Feature 的源回归和候选回归，四份容器回执各通过 53 项且零跳过。

Task 合入 `a6cdbcff0330bca389d374937e7e99fda8da835b`。Feature 只向验收分支 `codex/acceptance-v64-20261130` 投放 `index.html` 的一行产品变更。GitHub 合入版本、本地同步版本及受测候选均为 `4e5e07d343b0b0bc4ed51068acc7223eead3ba54`。参见 [Task PR #46](https://github.com/xfork24/devdesk-project-1/pull/46) 和 [Feature PR #47](https://github.com/xfork24/devdesk-project-1/pull/47)。

使用 `tests/live/audit_domain_delivery.py --require-packaged-handlers --require-delivery-evidence` 复核 GitHub、本地 Git、两个流程的冻结修订、四项人工确认、领域授权与领域包内报告器的 SHA-256。

### 工作区根目录 data

旧目录的项目库为 v62。Host 在兼容性检查阶段拒绝打开，按计划归档后，在工作区原 `data` 路径初始化 v64 并重新连接 `devdesk-project-1/main`。归档前后，全局库、领域登记库和两个旧项目库的 SHA-256 一致。

第二轮原 Task 发布的 HTTPS 连接超时，三次受限恢复均保留了失败记录。确认远端原分支尚未创建后，只在本地验收仓库设置同一 GitHub 仓库的 SSH 推送地址。通过工作流原有的人工返工入口，发布了此前已经验证的同一个 Task 提交并继续流程。

根流程 `746383a4-abf4-0b30-05af-da4133ab5415` 完成。四道常规人审及 Task 发布返工均通过各自门禁。独立测试 Red 有一项预期断言失败，Green 对同一冻结测试通过一项。Task 与 Feature 的源回归和候选回归各通过 53 项，零跳过。Task 合入 `c27fc5cb4255cb0765e516dbcf4aa6c9d209e004`。Feature 合入 `devdesk-project-1/main` 后，远端、本地工作树和受测候选均为 `2c048ceafba9242566296e138f983a5af17e7045`，最终 PR 只新增 `index.html` 的目标行。`audit_domain_delivery.py --data-root` 对工作区根 `data` 的实际记录复核通过。参见 [Task PR #48](https://github.com/xfork24/devdesk-project-1/pull/48) 和 [Feature PR #49](https://github.com/xfork24/devdesk-project-1/pull/49)。

## 验证范围

完整 Feature 两轮均使用 Codex 真实模型。其他 Harness 的当前结果见上表，五种 Harness 同时参与并调用商业模型的记录见既有跨 Harness 验收。原生 Linux amd64 的全链验证按发布范围另行安排。ZCode 随发布提供本地构建配方。
