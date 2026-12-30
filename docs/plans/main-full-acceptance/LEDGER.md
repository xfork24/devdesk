# 验收用例台账

[验收计划](PLAN.md)的执行记录。每次执行占一行，重跑另起一行，不改旧行。结果取值：通过、失败、修复后通过、未验证、待授权、环境无效。“对应问题”是计划开头的六个问题编号，0 表示准备工作。

`acceptance_ledger.py`（P0-03）完成后由它追加，未执行的用例见计划第五节。

## 执行记录

| 用例 | 次 | 对应问题 | 想证明什么 | 做法 | 提交 | 日期 | 结果 | 依据 | 问题 |
|---|---:|---:|---|---|---|---|---|---|---|
| P0-预检-1 | 1 | 0 | GitHub 令牌可用且权限足够 | 读取账号、权限范围和四个仓库的权限 | `ce5b70814` | 2026-12-30 | 通过 | 账号 `xfork24`，四个仓库均有推送和管理权限 | |
| P0-预检-2 | 1 | 0 | 能推送 `main` | `git push --dry-run origin main` | `ce5b70814` | 2026-12-30 | 通过 | 远端与本地一致，没有实际推送 | |
| P0-预检-3 | 1 | 0 | GLM 密钥可用 | 查询模型列表，不计费 | `ce5b70814` | 2026-12-30 | 通过 | 列表含 `glm-5.3-flash`。没有验证剩余额度 | |
| P0-预检-4 | 1 | 0 | Codex 登录有效 | 读取令牌的到期时间，没有发请求 | `ce5b70814` | 2026-12-30 | 通过 | 约 138 小时后到期。没有验证剩余额度 | |
| P0-预检-5 | 1 | 0 | 宿主环境齐全 | `scripts/check/doctor.sh` | `ce5b70814` | 2026-12-30 | 失败 | 只有 `github_authentication` 一项未过：`gh` 没有登录。执行时改用环境变量传令牌 | |
| P0-预检-6 | 1 | 0 | 可以长时间无人值守 | 查看供电、休眠、磁盘、Docker 和网络 | `ce5b70814` | 2026-12-30 | 通过 | 接电源、不休眠、可用 80 GB、Docker 8 核 8.2 GB | |
| P0-预检-7 | 1 | 2 | 本机识别模型齐全 | `ollama list` | `ce5b70814` | 2026-12-30 | 待授权 | 有 `glm-ocr`，缺 `LightOnOCR-3:4b`，见 U7 | |
| L0-01 | 1 | 1 | 现有目录检查能通过 | `check-defaults.sh`、`check-tool-definitions.py` | `ce5b70814` | 2026-12-30 | 通过 | 两项均通过。用例的其余检查尚未执行 | |
| L0-02 | 1 | 1 | 默认岗位选择完整 | 临时脚本解析 1,801 条记录 | `ce5b70814` | 2026-12-30 | 失败 | 251 个 Agent 的能力没有选 Spec，软件开发岗位没有改进目标 | Q1–Q6 |
| P0-07-1 | 1 | 0 | 能推送和删除远端分支 | 推送并删除 `acceptance/preflight` | `ce5b70814` | 2026-12-30 | 通过 | 两步均成功，分支已不存在 | |
| P0-07-2 | 1 | 0 | 候选版本能构建和启动 | 构建 Web Core、debug Host、签名、两个领域包，在 4492 启动隔离 Host | `ce5b70814` | 2026-12-30 | 通过 | 两个包均启用，Codex 登录已识别，Claude Code 未登录 | |
| P0-07-3 | 1 | 1 | 七种 Harness 都能准备运行环境 | `runtime.prepare`：pi、dsh、opencode、zcode、codex、mcode、claude_code | `ce5b70814` | 2026-12-30 | 通过 | dsh 70 秒，其余 2–3 秒。只证明环境就绪，不证明能对话 | |
| P0-07-4 | 1 | 1 | 并行探测真实会话 | 同时启动三个探测脚本 | `ce5b70814` | 2026-12-30 | 环境无效 | `revision_conflict: 配置目录已变化`，由脚本同时写全局目录引起。改为错开 4 秒启动 | |
| P0-07-5 | 1 | 1 | 软件开发默认岗位能真实对话 | 真实模型会话：Pi 5、OpenCode 1、ZCode 1、DSH 1 | `ce5b70814` | 2026-12-30 | 失败 | Pi、OpenCode、ZCode 共 7 个通过。DSH developer 报告 `write_attempt: refused`，但会话没有工具事件 | 模型没有尝试就自报被拒（推断） |
| P0-07-5 | 2–4 | 1 | DSH developer 能真实对话 | 同一探测重跑三次 | `ce5b70814` | 2026-12-30 | 通过 | 三次均通过。重跑不能证明第 1 次的原因，L0 阶段继续观察 | |
| P0-07-6 | 1 | 1 | 领域接入默认岗位能真实对话 | 7 个默认岗位的真实模型会话 | `ce5b70814` | 2026-12-30 | 通过 | 7 个均通过 | |
| P0-07-7 | 1 | 1 | Codex 能真实对话 | `agent-gpt-6-2-sol-tester` 真实会话 | `ce5b70814` | 2026-12-30 | 通过 | 会话完成 | |
| L0-02 | 2 | 1 | 默认岗位选择完整 | catalog-audit.py 逐岗位输出选择；先用新增检查在旧目录上复现 | `5c3b1e66d` | 2026-12-30 | 修复后通过 | 17 个默认绑定都有模型、Harness、工具、技能和 Spec。旧目录报 282 项，新目录 0 项 | Q1、Q5 |
| L0-04 | 1 | 1 | 三条主流程的每一步定义正确 | 审计脚本核对 Feature v31、Task v25、领域接入 v21 共 54 个节点 | `5c3b1e66d` | 2026-12-30 | 通过 | 依赖、来源端口、字段、工具参数、Delivery、Spec、返工去向 0 个问题，等人的节点没有时限。故意改坏 5 处全部报出。L0/workflows.md |  |
| L0-05 | 1 | 1 | 其余流程同样正确 | 同一脚本核对其余 12 条当前流程共 17 个节点 | `5c3b1e66d` | 2026-12-30 | 通过 | 0 个问题。L0/workflows.md |  |
| L0-01 | 2 | 1 | 现有目录检查能通过 | check-defaults.sh、check-permissions.sh、configuration_usage.py、check-architecture.sh、catalog-audit.py | `5c3b1e66d` | 2026-12-30 | 通过 | 全部退出 0。审计 0 个问题，3 项例外写明理由 | Q3 |
| L0-03 | 1 | 1 | “未选择”的项目有明确结论 | 逐项查源码、提交历史和读取方 | `5c3b1e66d` | 2026-12-30 | 通过 | Q1、Q5 已修复；Q2 改页面说明；Q3、Q4、Q6 有结论，见问题表 | Q1–Q6 |
| L1-07 | 1 | 2 | 外部扩展 `material.document/1` · 签名、安装、调用、升级、撤销 · 未签名或被改动的扩展不能加载 | external_extension.py：23 项检查，含未签名、不受信任、篡改、摘要不符、升级、降级、重启、撤销、注销 | `2410163d3` | 2026-12-30 | 通过 | ext/report.json |  |
| L1-05 | 1 | 2 | 材料处理 19 项操作 · `document_materials.py`、`material_v4.py`，每项操作一例正例一例反例 · 文件能用独立库读回，内容一致 | material_operations.py：19 项操作各一正一反，另在外部扩展下重复一遍 | `2410163d3` | 2026-12-30 | 通过 | entry/material_operations.log |  |
| L1-06 | 1 | 2 | `ocr.local/1`、`ocr.lighton/1` · `ocr_local_models.py`，另测引擎停掉再恢复 · 停掉时明确报错，恢复后同一请求可重试成功 | ocr_local_models.py --profiles ocr.local 与 --outage：52 个字段中 GLM-OCR 完全正确 41 个；停掉引擎时报 dependency_unavailable，恢复后同一请求成功 | `2410163d3` | 2026-12-30 | 通过 | entry/ocr_local.log |  |
| F-01 | 1 | 3 | 12 个内置服务的定义正确 | service_definitions.py 与 list-services.py：12 个服务的标题、说明、模式、输入输出、依赖和内外属性与 service.json 逐项一致 | `bf972e4df` | 2026-12-30 | 通过 | services/definitions.json |  |
| L1-01 | 1 | 2 | 能力目录 · 比较 `query.domain.l1_catalog`、扩展清单、SDK 的 `catalog.json` 和页面 · 四处一致 | service_definitions.py：目录查询、/capabilities、SDK 目录三处一致，5 个扩展、19 项材料操作与工具定义相同。页面读取同一查询 | `bf972e4df` | 2026-12-30 | 通过 | services/definitions.json |  |
| L0-06 | 1 | 1 | Delivery、Spec、Standard 定义并关联正确 | specification_matrix.py：平台 6、软件开发 32、领域接入 32 个 Delivery 各一份合格样本，全部通过；184 份不合格样本全部被拒并指出位置。Standard 流程闭包由 catalog_audit 核对 | `972e5c9c6` | 2026-12-30 | 通过 | L0/specification-matrix-software.json |  |
| F-03 | 1 | 3 | 内外边界正确 | service_boundary.py：3 个公开服务可发布、授权、外部调用；9 个内部服务不能发布、授权或用外部令牌访问；令牌撤销后立即失效，共 87 项检查 | `972e5c9c6` | 2026-12-30 | 通过 | services/boundary.json |  |
| D-01 | 1 | 3 | `package_driver_modes.py` 用替身覆盖“每条入口流程 × 四种方式”，证明机制可用。 | package_driver_modes.py：两个内置包的 6 条独立入口流程各用 manual、rust、agent、agent_auto 启动一次，24 格全部进入预期步骤 | `f8126610c` | 2026-12-30 | 通过 | entry/driver_modes.log |  |
| L1-02 | 1 | 2 | `core.workspace/1` · 准备、写入、快照、导出 4 个工具 · 内容摘要一致，越界路径被拒 | phase4_l2_capabilities 与 extension_spi：准备、写入、快照、导出的摘要一致，缺少制品引用和越界路径被拒 | `f8126610c` | 2026-12-30 | 通过 | entry/l1_workspace.log |  |
| L0-09 | 1 | 1 | 默认 Agent 能真实工作 | probe_default_combinations.py：软件开发 8 个默认组合全部通过；领域接入在读取项目默认配置时报“配置不存在” | `2a8263d18` | 2026-12-30 | 失败 | L0/combos-domain-onboarding-1-failed.json | Q21 |
| F-04 | 1 | 3 | 调用机制可靠 | service_races.py（重放、并发、取消、撤销授权、错误游标、150 页批量）与 service_intake_site、service_handoff 全部通过；150 行识别结果与原件零差异 | `a3698c9a8` | 2026-12-30 | 通过 | entry/service_races-3.log |  |
| L0-08 | 1 | 1 | MCP 与外部接口可用 | tool_integrations 42 项（含 4 项真实 Docker：MCP 两个协议版本与两种传输、HTTP 副作用与超时恢复、OAuth PKCE 换取/刷新/撤销、未授权私网地址被拒）；probe_tool_integrations.py 由真实 Codex 调用 HTTP、MCP 和技能，重启后沿用同一冻结绑定，日志与数据中没有令牌 | `6a1e68602` | 2026-12-30 | 通过 | entry/out/tool-integrations-4.json |  |
| L0-11 | 1 | 1 | 版本冻结正确 | version_freeze.py：流程、交付类型、Spec 在实例运行中发布新修订；旧实例按旧规范产出 ALPHA，新实例按新规范产出 OMEGA，旧修订仍可读 | `6a1e68602` | 2026-12-30 | 通过 | L0/version-freeze.json |  |
| L0-09 | 2 | 1 | 默认 Agent 能真实工作 | probe_default_combinations.py 两个包的默认组合 12 个全部通过（Pi、OpenCode、DSH、ZCode + GLM）；Codex 由 L0-08 与 L0-10 的真实会话覆盖。Claude Code、MCode、MiniMax、DeepSeek 没有账号，未验证 | `6a1e68602` | 2026-12-30 | 修复后通过 | L0/combos-domain-onboarding.json | Q21 |
| P0-01 | 1 | 0 | 确认 U1–U4 的答复，记录候选提交和工作区状态 | U1–U4 已确认，U5–U9 按默认处理；候选提交 ce5b70814，工作区干净 | `e2d5e594a` | 2026-12-30 | 通过 | PLAN.md |  |
| P0-02 | 1 | 0 | 建 `$E/venv`，执行 `pip install -r scripts/check/requirements.txt` | Python 3.13.11 虚拟环境，依赖按 requirements.txt 安装 | `e2d5e594a` | 2026-12-30 | 通过 | venv |  |
| P0-03 | 1 | 0 | 实现上面四个工具，测试通过后提交 | 台账、步骤等待归因、集群延迟、目录审计四个工具及测试已提交 | `e2d5e594a` | 2026-12-30 | 通过 | tools/final-tests.log |  |
| P0-06 | 1 | 0 | 启动隔离 Host（端口 4492，新数据目录），准备运行时，导入 GLM 与 Codex 登录，确认 `query.domain.active` 列出两个包 | 隔离 Host 4492、4493、4494 各用新数据目录启动，七种运行时就绪，GLM 与 Codex 登录可用，两个领域包均启用 | `e2d5e594a` | 2026-12-30 | 通过 | l0-1-host.log |  |
| P0-07 | 1 | 0 | 权限演练：启动和停止 Host、读取凭据、起停容器、推送并删除 `acceptance/preflight` 分支、各发一次最小的 GLM 和 Codex 请求。出现的拦截和弹窗一次性列给你 | 起停 Host、读取凭据、起停容器、推送并删除 acceptance/preflight 分支，见 P0-07-1 至 P0-07-7 | `e2d5e594a` | 2026-12-30 | 通过 | tools/final-tests.log |  |
| P0-08 | 1 | 0 | 登记全部用例，`acceptance_ledger.py check` 能列出完整的待办 | acceptance_ledger.py check 列出 164 个用例及待办 | `e2d5e594a` | 2026-12-30 | 通过 | PLAN.md |  |
| G-03 | 1 | 1、2、5 | `check.sh` 中的全部 Node 与 Python 用例 | check.sh 中 24 组 Node 与 Python 用例逐组执行，全部通过；最终提交在阶段 9 重跑 | `9196009a8` | 2026-12-30 | 通过 | entry/results.txt |  |
| O-02 | 1 | 3 | 需要人参与时同样正确 | acceptance.py --approval interactive，端口 4493。H1、H2、H3、三次提问都送达并处理，流程走到交接完成；本机操作员办理首单并重新查看目录。H3 在服务页面签署的同时，另一操作员在工作流页面确认了同一张卡片，申请此后一直是 running | `a06226753` | 2026-12-30 | 失败 | O-02-watch.log；onboarding/O-02-first-order.json | Q22 |
| L1-03 | 1 | 2 | `engineering.git/1` · 在 `devdesk-project-2` 上建工作树、提交、推送、开 PR、合并 · 远端状态与回执一致，重试不产生第二个 PR | O-01 的受托研发在新建私有仓库 xfork24/equipment-inspection6 上建工作树、提交、推送、开 PR、合并；用 git ls-remote 与平台回执比对。发布步骤重放由 G-03 的用例覆盖 | `a06226753` | 2026-12-30 | 通过 | PR 编号 1、候选与合入提交 36a362e57 三处一致；远端只有一个 PR；功能分支 6682fe9a0 |  |
| O-02 | 2 | 3 | 需要人参与时同样正确 | 人工审批方式接入点检日报（agent_auto，端口 4493）。H1、H2、H3 和提问都送达、答复并继续，H1 等待期间没有超时；部署 Q22 修复后，原来卡住的申请 03:20:50 自行完成，没有重做任何步骤。verdict 脚本的第 2、3 条仍报不满足：review 与 verify_delivery 各在原会话内补交一次格式，不是返工 | `a06226753` | 2026-12-30 | 修复后通过 | E/O-02-watch.log、data-acceptance/interactive-1/report.md | Q19、Q22 |
| L0-13 | 1 | 1 | 页面显示与实际配置一致 | 新增常驻浏览器用例 page-fidelity.spec.ts：两个领域包各自安装后，逐个打开每个代理和能力的页面，模型、Harness、工具、技能、规范、角色和能力的引用与目录记录比对，共 9,805 处全部一致；模型、Harness、沙箱、技能、角色、能力、交付类型、规范和流程 9 个列表与目录条目逐项相同 | `830b1872c` | 2026-12-30 | 通过 | E/L0/page-fidelity.log |  |
| D-02 | 1 | 3 | 软件开发 · `manual` · 在 `devdesk-project-2` 完成一个小 Feature，每一步由我以操作员身份派发 | l0-1 上以 manual 方式完成“日志脱敏命令”：每一步由操作员派发和接纳，三次评审、最终合并由人确认；02:46 开始，07:00 流程 completed，远端分支头 9e001274 与批准的候选一致。另行克隆后运行 tests/run.sh 并手工输入边界样例 | `bf06fcd62` | 2026-12-30 | 通过 | drivers/manual.log |  |
| D-03 | 1 | 3 | 软件开发 · `rust` · 另一个小 Feature，由内核规则推进 | l0-1 上以 rust 方式完成“时长解析函数”：规则调度推进到评审退回，随后按设计移交调度 Agent 返工并跟到结束；07:01 流程 completed，远端分支头 333ec639 与批准的候选一致。另行克隆后 node --test 8 项通过 | `bf06fcd62` | 2026-12-30 | 通过 | drivers/rust.log | 观察：评审退回类异常处理后不会自动交回 rust，只有外部原因才会；设计文档表述含糊 |
| D-04 | 1 | 3 | 软件开发 · `agent` · 另一个小 Feature，主管按固定流程调度 | l0-1 上以 agent 方式完成“分页摘要函数”：主管 Agent 按固定流程派发、验收和推进，流程 completed；远端分支头与批准的候选 af7769d8 一致。另行拉取候选运行 16 项用例和 12 组手工输入，结果符合需求 | `bf06fcd62` | 2026-12-30 | 通过 | drivers/agent.log |  |
| D-05 | 1 | 3 | 软件开发 · `agent_auto` · 另一个小 Feature，主管自行规划。O-01 的受托研发作为第二份证据 | l0-1 上以 agent_auto 方式完成“合并区间函数”：主管自行编写计划，经 4 次修正后被接受，07:00 启动、07:15:57 流程 completed；远端分支头与批准的候选 e46b55f1 一致。独立拉取运行 10 项用例和手工边界输入，结果符合需求 | `bf06fcd62` | 2026-12-30 | 通过 | drivers/agent_auto.log | 观察：计划缺口一次只报一项，主管来回修正 4 次 |
| AK-01 | 1 | 5 | 正常完成的逐步轨迹与人工期望表一致，故意注入的差异能被发现 | `-B tests/entrypoints/runtime_parity.py planted; -B tests/entrypoints/runtime_parity.py same` | `0441a16a0` | 2026-12-30 | 通过 | parity-planted-1 + parity-1 ， $E/cluster/runs/parity-planted-1 rc=0 52s |  |
| AK-02 | 1 | 5 | 业务拒绝、抛错、非法效果的终态和原因两端一致 | `-B tests/entrypoints/runtime_parity.py same; -B tests/entrypoints/runtime_failures.py --host` | `09eec9eb3` | 2026-12-30 | 通过 | parity-1 + failures-1 ， $E/cluster/runs/parity-1 rc=0 157s |  |
| AK-04 | 1 | 5 | 处理器超时和 Docker 停止都不造成业务终态失败 | `-B tests/entrypoints/runtime_failures.py --host` | `09eec9eb3` | 2026-12-30 | 通过 | failures-1 ， $E/cluster/runs/failures-1 rc=0 140s |  |
| AK-05 | 1 | 5 | 提交前后和外部调用返回后断库，原身份继续且外部调用不重复 | `-B tests/entrypoints/runtime_continuity.py --host` | `09eec9eb3` | 2026-12-30 | 通过 | continuity-1 ， $E/cluster/runs/continuity-1 rc=0 138s |  |
| AK-06 | 1 | 5 | 等待人工、计算中、已派发时取消，两端状态序列一致 | `-B tests/entrypoints/runtime_states.py cancel` | `09eec9eb3` | 2026-12-30 | 通过 | states-1 ， $E/cluster/runs/states-1 rc=0 73s |  |
| AK-08 | 1 | 5 | requester_id 与 created_at 有值且不能伪造 | `-B tests/entrypoints/runtime_semantics.py --host` | `09eec9eb3` | 2026-12-30 | 通过 | semantics-1 ， $E/cluster/runs/semantics-1 rc=0 62s |  |
| AK-09 | 1 | 5 | 违反实体 Schema 的写入被拒且无部分写入 | `-B tests/entrypoints/runtime_semantics.py --host` | `09eec9eb3` | 2026-12-30 | 通过 | semantics-1 ， $E/cluster/runs/semantics-1 rc=0 62s |  |
| AK-10 | 1 | 5 | 生产历史可离线重算，不兼容解释器停住并保留原单 | `-B tests/entrypoints/runtime_replay.py --host; -B tests/entrypoints/runtime_parity.py same; -B tests/entrypoints/runtime_execution.py --host` | `0441a16a0` | 2026-12-30 | 通过 | replay-1 + parity-1 + execution-1 ， $E/cluster/runs/replay-1 rc=0 88s |  |
| AK-11 | 1 | 5 | 等人超过步骤期限后仍能继续 | `-B tests/entrypoints/runtime_semantics.py --host` | `09eec9eb3` | 2026-12-30 | 通过 | semantics-1 ， $E/cluster/runs/semantics-1 rc=0 62s |  |
| AT-03 | 1 | 5 | 拒绝、审批过期重批、撤权后由他人重批 | `-B tests/entrypoints/runtime_saga_settlement.py --host; -B tests/entrypoints/runtime_saga.py --host` | `ce8d477d9` | 2026-12-30 | 通过 | saga-settlement-1 + saga-full-1 ， $E/cluster/runs/saga-settlement-1 rc=0 74s |  |
| AT-17 | 1 | 5 | 退款被拒或审批过期，重新授权后只退一次 | `-B tests/entrypoints/runtime_saga_settlement.py --host` | `f0ee857cc` | 2026-12-30 | 通过 | saga-settlement-1 ， $E/cluster/runs/saga-settlement-1 rc=0 74s |  |
| AT-25 | 1 | 5 | 占用、许可、核销、撤权四处提交后断连，至多生效一次 | `-B tests/entrypoints/runtime_saga.py --host` | `ce8d477d9` | 2026-12-30 | 通过 | saga-full-1 ， $E/cluster/runs/saga-full-1 rc=0 270s |  |
| AC-04 | 1 | 5 | 续租时 5.6 秒锁等待不换代 | `-B tests/entrypoints/runtime_continuity.py --host` | `09eec9eb3` | 2026-12-30 | 通过 | continuity-1 ， $E/cluster/runs/continuity-1 rc=0 138s |  |
| AC-10 | 1 | 5 | 一单归档持续失败不挡住其余 20 单 | `-B tests/entrypoints/runtime_backlog.py --host` | `09eec9eb3` | 2026-12-30 | 通过 | backlog-1 ， $E/cluster/runs/backlog-1 rc=0 124s |  |
| AH-05 | 1 | 5 | 一个节点 Docker 损坏，请求由健康节点完成 | `-B tests/entrypoints/runtime_failures.py --host` | `09eec9eb3` | 2026-12-30 | 通过 | failures-1 ， $E/cluster/runs/failures-1 rc=0 140s |  |
| AT-18 | 1 | 5 | 扣款在途时目标换证，旧回执仍入账 | `-B tests/entrypoints/runtime_saga_targets.py --host` | `843f5b9a6` | 2026-12-30 | 通过 | saga-targets-1 ， $E/cluster/runs/saga-targets-1 rc=0 214s |  |
| AT-20 | 1 | 5 | 确认已生效而回执晚到或无正文，订单仍完成 | `-B tests/entrypoints/runtime_saga_targets.py --host` | `843f5b9a6` | 2026-12-30 | 通过 | saga-targets-1 ， $E/cluster/runs/saga-targets-1 rc=0 214s |  |
| AT-21 | 1 | 5 | 完成后两次退款共用余额，并发重复申请不超额 | `-B tests/entrypoints/runtime_saga_contract.py --host` | `843f5b9a6` | 2026-12-30 | 通过 | saga-contract-1 ， $E/cluster/runs/saga-contract-1 rc=0 56s |  |
| AT-22 | 1 | 5 | 扣款后包撤销或租约耗尽，请求有下一动作 | `-B tests/entrypoints/runtime_saga_settlement.py --host; -B tests/entrypoints/runtime_saga_contract.py --host; -B tests/entrypoints/runtime_saga_manual.py --host` | `843f5b9a6` | 2026-12-30 | 通过 | saga-settlement-1 + saga-contract-1 + saga-manual-1 ， $E/cluster/runs/saga-settlement-1 rc=0 74s |  |
| AT-23 | 1 | 5 | 一单两种支付和批次部分被拒 | `-B tests/entrypoints/runtime_saga_payment.py --host` | `843f5b9a6` | 2026-12-30 | 通过 | saga-payment-1 ， $E/cluster/runs/saga-payment-1 rc=0 44s |  |
| AT-05 | 1 | 5 | 滞后副本的否定回执不算证明，更换收款方不重扣 | `-B tests/entrypoints/runtime_saga_isolation.py --host` | `843f5b9a6` | 2026-12-30 | 通过 | saga-isolation-1 ， $E/cluster/runs/saga-isolation-1 rc=0 160s |  |
| AT-24 | 1 | 5 | 一个目标挂起不影响另一目标派发 | `-B tests/entrypoints/runtime_saga_isolation.py --host` | `843f5b9a6` | 2026-12-30 | 通过 | saga-isolation-1 ， $E/cluster/runs/saga-isolation-1 rc=0 160s |  |
| AT-06 | 1 | 5 | 子请求不能拥有事务，登记前拒绝，另一单库存不受影响 | `-B tests/entrypoints/runtime_saga_orders.py --host` | `843f5b9a6` | 2026-12-30 | 通过 | saga-orders-1 ， $E/cluster/runs/saga-orders-1 rc=0 157s |  |
| AT-07 | 1 | 5 | 不可逆发货前后取消，未回滚部分由具名人结案 | `-B tests/entrypoints/runtime_saga_orders.py --host` | `843f5b9a6` | 2026-12-30 | 通过 | saga-orders-1 ， $E/cluster/runs/saga-orders-1 rc=0 157s |  |
| AT-13 | 1 | 5 | 子请求不能拥有事务，父子撤销先后无从发生 | `-B tests/entrypoints/runtime_saga_orders.py --host` | `843f5b9a6` | 2026-12-30 | 通过 | saga-orders-1 ， $E/cluster/runs/saga-orders-1 rc=0 157s |  |
| AT-14 | 1 | 5 | 发货许可前、许可后未回包、成功丢回执时取消 | `-B tests/entrypoints/runtime_saga_orders.py --host` | `843f5b9a6` | 2026-12-30 | 通过 | saga-orders-1 ， $E/cluster/runs/saga-orders-1 rc=0 157s |  |
| AT-15 | 1 | 5 | 第一次的未执行证明不能释放第二次尝试 | `-B tests/entrypoints/runtime_saga_orders.py --host` | `843f5b9a6` | 2026-12-30 | 通过 | saga-orders-1 ， $E/cluster/runs/saga-orders-1 rc=0 157s |  |
| AT-16 | 1 | 5 | 预留丢回执，三项批次分别成功、未生效、未知 | `-B tests/entrypoints/runtime_saga_orders.py --host` | `843f5b9a6` | 2026-12-30 | 通过 | saga-orders-1 ， $E/cluster/runs/saga-orders-1 rc=0 157s |  |
| AT-27 | 1 | 5 | 钱款用例改走 HTTPS 与真实查单间隔结论一致 | `-B tests/entrypoints/runtime_saga_tls.py --host` | `843f5b9a6` | 2026-12-30 | 通过 | saga-tls-1 ， $E/cluster/runs/saga-tls-1 rc=0 401s |  |
| AT-04 | 1 | 5 | 三处崩溃和迟到回执组合成一条完整订单 | `-B tests/entrypoints/runtime_saga.py --host; -B tests/entrypoints/runtime_saga_promotion.py --layout; -B tests/entrypoints/runtime_saga_promotion.py --layout; -` | `843f5b9a6` | 2026-12-30 | 通过 | saga-full-1 + saga-promotion-v1-1 + saga-promotion-v2-1 + saga-tls-1 ， $E/cluster/runs/saga-full-1 rc=0 270s |  |
| AT-01 | 1 | 5 | 同一付款换键、换包版本重试只扣一次 | `-B tests/entrypoints/domain_runtime.py --topology machines --suite T; -B tests/entrypoints/domain_runtime.py --topology machines --suite C; -B tests/entrypoints` | `843f5b9a6` | 2026-12-30 | 通过 | suite-T-1 + suite-C-1 + occupations-1 ， $E/cluster/runs/suite-T-1 rc=0 78s |  |
| AT-09 | 1 | 5 | 双 Control 同键提交和跨项目操作同一商户订单 | `-B tests/entrypoints/domain_runtime.py --topology machines --suite C; -B tests/entrypoints/runtime_directory.py --host` | `843f5b9a6` | 2026-12-30 | 通过 | suite-C-1 + directory-1 ， $E/cluster/runs/suite-C-1 rc=0 31s |  |
| AC-07 | 1 | 5 | 同库与跨库委托三处断网，子请求唯一、采纳一次 | `-B tests/entrypoints/runtime_directory.py --host` | `843f5b9a6` | 2026-12-30 | 通过 | directory-1 ， $E/cluster/runs/directory-1 rc=0 118s |  |
| AC-08 | 1 | 5 | 两个服务争用同一占用并迁移账本，只有一个所有者 | `-B tests/entrypoints/runtime_directory.py --host; -B tests/entrypoints/runtime_occupations.py --host` | `843f5b9a6` | 2026-12-30 | 通过 | directory-1 + occupations-1 ， $E/cluster/runs/directory-1 rc=0 118s |  |
| AT-08 | 1 | 5 | 恢复旧库后重放，备份后的交易不丢不重 | `-B tests/entrypoints/domain_runtime.py --topology machines --suite K` | `843f5b9a6` | 2026-12-30 | 通过 | suite-K-1 ， $E/cluster/runs/suite-K-1 rc=0 68s |  |
| AK-07 | 1 | 5 | 撤销、锁定、禁止外发、越界、过期快照和篡改都在同一步拒绝且无副作用 | `-B tests/entrypoints/domain_runtime.py --topology machines --suite J; -B tests/entrypoints/domain_runtime.py --topology machines --suite Q; -B tests/entrypoints` | `0441a16a0` | 2026-12-30 | 通过 | suite-J-1 + suite-Q-1 + suite-V-1 + execution-1 + parity-1 ， $E/cluster/runs/suite-J-1 rc=0 39s |  |
| AK-14 | 1 | 5 | 真实点检日报经本地 OCR、复核、换进程后结果与独立复算一致 | `-B tests/entrypoints/runtime_inspection.py --report` | `843f5b9a6` | 2026-12-30 | 失败 | inspection-both-1 ， $E/cluster/runs/inspection-both-1/suite.log rc=1 25s load=81 | 外部包缺陷：equipment-inspection 1.0.1 的 plant_area 裁剪框止于 588 像素，手写 NORTH 6 延至 592 像素，本机 glm-ocr 高置信读成 NORTH；集群与开发 Host 结果相同，与集群无关。2026-12-29 的 RESULTS.md 已记录同一问题。改用 runtime_candidate.py --widen-area 从同一源码构建的测试包 1.0.2 验证 |
| AT-08 | 2 | 5 | 恢复旧库后重放，备份后的交易不丢不重 | `-B tests/entrypoints/domain_runtime.py --topology machines --suite K` | `843f5b9a6` | 2026-12-30 | 通过 | suite-K-2 ， $E/cluster/runs/suite-K-2 rc=0 79s |  |
| AK-13 | 1 | 5 | 缺少扩展或能力的包在预检阶段被拒并列全缺项 | `-B tests/entrypoints/runtime_children.py both; -B tests/entrypoints/runtime_children.py builtin` | `843f5b9a6` | 2026-12-30 | 通过 | children-1 + children-builtin-1 ， $E/cluster/runs/children-1 rc=0 176s |  |
| AK-14 | 2 | 5 | 真实点检日报经本地 OCR、复核、换进程后结果与独立复算一致 | `-B tests/entrypoints/domain_runtime.py --topology machines --suite D; -B tests/entrypoints/runtime_inspection.py --report` | `6a2b536ce` | 2026-12-30 | 修复后通过 | suite-D-2 + inspection-both-2 ， $E/cluster/runs/suite-D-2 rc=0 41s |  |
| AC-02 | 1 | 5 | 4 个 Runtime 领取同一批，执行区间重叠且每单一次 | `-B tests/entrypoints/domain_runtime.py --topology machines --suite L` | `6a2b536ce` | 2026-12-30 | 通过 | suite-L-1 ， $E/cluster/runs/suite-L-1 rc=0 31s |  |
| AC-03 | 1 | 5 | 暂停超过租约的进程恢复后不能提交，也不能续租 | `-B tests/entrypoints/domain_runtime.py --topology machines --suite E; -B tests/entrypoints/runtime_continuity.py --host` | `09eec9eb3` | 2026-12-30 | 通过 | suite-E-1 + continuity-1 ， $E/cluster/runs/suite-E-1 rc=0 24s |  |
| AT-02 | 1 | 5 | 两单竞争最后一件，三种先后各 20 次只有一单成功 | `-B tests/entrypoints/runtime_saga_rivals.py --host` | `6a2b536ce` | 2026-12-30 | 失败 | saga-rivals-4 ， $E/cluster/runs/saga-rivals-4/suite.log rc=1 454s load=34 | 测试环境：测试目标声明 600 毫秒后即可查单，发送权限随之到期；本机数据库往返慢于 600 毫秒时许可作废重来（实测一次丢失发生在核销后 829 毫秒），反复退避超过用例的 40 秒。没有多发一笔。用例改用协议默认的查单间隔（发送窗口 2.5 秒）后重跑 |
| AT-10 | 1 | 5 | 100 元并发两笔 70 元退款三种先后各 20 次只退一笔；40 已退 60 未知时再退被拒 | `-B tests/entrypoints/runtime_saga_rivals.py --host` | `6a2b536ce` | 2026-12-30 | 失败 | saga-rivals-4 ， $E/cluster/runs/saga-rivals-4/suite.log rc=1 454s load=34 | 测试环境：测试目标声明 600 毫秒后即可查单，发送权限随之到期；本机数据库往返慢于 600 毫秒时许可作废重来（实测一次丢失发生在核销后 829 毫秒），反复退避超过用例的 40 秒。没有多发一笔。用例改用协议默认的查单间隔（发送窗口 2.5 秒）后重跑 |
| AT-12 | 1 | 5 | 确认、取消、到期三方竞争，四种先后各 20 次，订单与库存一致 | `-B tests/entrypoints/runtime_saga_rivals.py --host` | `6a2b536ce` | 2026-12-30 | 失败 | saga-rivals-4 ， $E/cluster/runs/saga-rivals-4/suite.log rc=1 454s load=34 | 测试环境：测试目标声明 600 毫秒后即可查单，发送权限随之到期；本机数据库往返慢于 600 毫秒时许可作废重来（实测一次丢失发生在核销后 829 毫秒），反复退避超过用例的 40 秒。没有多发一笔。用例改用协议默认的查单间隔（发送窗口 2.5 秒）后重跑 |
| AC-05 | 1 | 5 | 事件顺序、跨 Control 续读、Webhook 丢失与重复可去重 | `-B tests/entrypoints/runtime_storage_checks.py --host; -B tests/entrypoints/domain_runtime.py --topology machines --suite H` | `6a2b536ce` | 2026-12-30 | 通过 | storage-checks-1 + suite-H-1 ， $E/cluster/runs/storage-checks-1 rc=0 38s |  |
| AH-12 | 1 | 5 | 永久下线的节点可移除并提升最低协议 | `-B tests/entrypoints/runtime_registry.py --host` | `6a2b536ce` | 2026-12-30 | 通过 | registry-1 ， $E/cluster/runs/registry-1 rc=0 205s |  |
| AT-02 | 2 | 5 | 两单竞争最后一件，三种先后各 20 次只有一单成功 | `-B tests/entrypoints/runtime_saga_rivals.py --host` | `6a2b536ce` | 2026-12-30 | 修复后通过 | saga-rivals-5 ， $E/cluster/runs/saga-rivals-5 rc=0 736s |  |
| AT-10 | 2 | 5 | 100 元并发两笔 70 元退款三种先后各 20 次只退一笔；40 已退 60 未知时再退被拒 | `-B tests/entrypoints/runtime_saga_rivals.py --host` | `6a2b536ce` | 2026-12-30 | 修复后通过 | saga-rivals-5 ， $E/cluster/runs/saga-rivals-5 rc=0 736s |  |
| AT-12 | 2 | 5 | 确认、取消、到期三方竞争，四种先后各 20 次，订单与库存一致 | `-B tests/entrypoints/runtime_saga_orders.py --host; -B tests/entrypoints/runtime_saga_rivals.py --host` | `6a2b536ce` | 2026-12-30 | 修复后通过 | saga-orders-1 + saga-rivals-5 ， $E/cluster/runs/saga-orders-1 rc=0 157s |  |
| AC-11 | 1 | 5 | 并发发布只成功一个，配置不同的副本停写 | `-B tests/entrypoints/runtime_registry.py --host; -B tests/entrypoints/runtime_policy.py --host` | `6a2b536ce` | 2026-12-30 | 通过 | registry-1 + policy-1 ， $E/cluster/runs/registry-1 rc=0 205s |  |
| AH-14 | 1 | 5 | 运行中调整并发、公钥和令牌，无停写 | `-B tests/entrypoints/runtime_policy.py --host` | `6a2b536ce` | 2026-12-30 | 通过 | policy-1 ， $E/cluster/runs/policy-1 rc=0 248s |  |
| AC-15 | 1 | 5 | 两租户同键互不可见，一方占满订阅不影响另一方 | `-B tests/entrypoints/runtime_tenants.py --host` | `1519a7151` | 2026-12-30 | 通过 | tenants-1 ， $E/cluster/runs/tenants-1 rc=0 169s |  |
| AH-13 | 1 | 5 | 一个服务的数据库停机不影响其他服务启动和受理 | `-B tests/entrypoints/runtime_members.py --host` | `1519a7151` | 2026-12-30 | 失败 | members-1 ， $E/cluster/runs/members-1/suite.log rc=1 435s load=139 | 环境：系统负载 183 时 72 个服务的 Control 在 65 秒内没有开始监听，提交被拒绝连接。就绪时间随负载成倍变化：3/24 个服务当时要 10.0/32.7 秒，负载降到 40 以下后为 3 个 1.8 秒、24 个 5.4 秒、72 个 12.5 秒；数据库停机、错误配置、占锁各项两次都通过 |
| AH-04 | 1 | 5 | 数据库、对象存储、目标半开连接在期限内识别并恢复 | `-B tests/entrypoints/runtime_clients.py --host` | `1519a7151` | 2026-12-30 | 失败 | clients-1 ， $E/cluster/runs/clients-1/suite.log rc=1 343s load=183 | 产品缺陷（诊断）：主机名有多个地址时，驱动只返回最后一个地址的错误。localhost 先解析到 127.0.0.1（服务端不支持 TLS）再到 ::1（拒绝连接），证书问题被报成 runtime_storage，运维看不到 database.untrusted。不影响安全，密码没有发出。已在 line.rs 记住不受信的原因并补单元测试 |
| AH-13 | 2 | 5 | 一个服务的数据库停机不影响其他服务启动和受理 | `-B tests/entrypoints/runtime_members.py --host` | `1519a7151` | 2026-12-30 | 通过 | members-2 ， $E/cluster/runs/members-2 rc=0 186s |  |
| AH-15 | 1 | 5 | 业务停滞告警，适配器许可后失联先查单 | `-B tests/entrypoints/domain_runtime.py --topology machines --suite S; -B tests/entrypoints/runtime_saga.py --host; -B tests/entrypoints/runtime_operators.py --h` | `1519a7151` | 2026-12-30 | 通过 | suite-S-1 + saga-full-1 + operators-1 ， $E/cluster/runs/suite-S-1 rc=0 41s |  |
| AC-12 | 1 | 5 | 重复导入只有一份，旧游标要求重新同步 | `-B tests/entrypoints/domain_runtime.py --topology machines --suite F; -B tests/entrypoints/runtime_retention.py --host` | `5a3e93006` | 2026-12-30 | 通过 | suite-F-1 + retention-full-1 ， $E/cluster/runs/suite-F-1 rc=0 47s |  |
| AH-11 | 1 | 5 | 带在途扣款滚动升级再回退 | `-B tests/entrypoints/domain_runtime.py --topology machines --suite U; -B tests/entrypoints/domain_runtime.py --topology machines --suite R` | `6a2b536ce` | 2026-12-30 | 通过 | suite-U-1 + suite-R-1 ， $E/cluster/runs/suite-U-1 rc=0 41s |  |
| AC-09 | 1 | 5 | 上传后崩溃、清理与引用并发、对象损坏不交付 | `-B tests/entrypoints/domain_runtime.py --topology machines --suite E; -B tests/entrypoints/domain_runtime.py --topology machines --suite S; -B tests/entrypoints` | `5a3e93006` | 2026-12-30 | 通过 | suite-E-1 + suite-S-1 + retention-full-1 + objects-1 ， $E/cluster/runs/suite-E-1 rc=0 24s |  |
| AH-04 | 2 | 5 | 数据库、对象存储、目标半开连接在期限内识别并恢复 | `-B tests/entrypoints/runtime_clients.py --host; -B tests/entrypoints/runtime_objects.py --outage` | `5a3e93006` | 2026-12-30 | 修复后通过 | clients-2 + objects-1 ， $E/cluster/runs/clients-2 rc=0 328s |  |
| AH-10 | 1 | 5 | 主对象存储和两份存储各停 300 秒，引用不丢、积压清空 | `-B tests/entrypoints/runtime_objects.py --outage` | `5a3e93006` | 2026-12-30 | 通过 | objects-1 ， $E/cluster/runs/objects-1 rc=0 864s |  |
| AH-03 | 1 | 5 | 依次停 Control 与整台应用节点，事件续读完整 | `-B tests/entrypoints/domain_runtime.py --topology machines --suite HA` | `5a3e93006` | 2026-12-30 | 通过 | suite-HA-1 ， $E/cluster/runs/suite-HA-1 rc=0 162s |  |
| AH-06 | 1 | 5 | 负载下计划内切换数据库，已确认记录不丢 | `-B tests/entrypoints/domain_runtime.py --topology machines --suite WAL` | `5a3e93006` | 2026-12-30 | 通过 | suite-WAL-1 ， $E/cluster/runs/suite-WAL-1 rc=0 25s |  |
| AH-07 | 1 | 5 | 持续写入时 30 次强杀主库，已确认请求零丢失 | `-B tests/entrypoints/runtime_failover.py crash` | `5a3e93006` | 2026-12-30 | 失败 | failover-crash30-1 ， $E/cluster/runs/failover-crash30-1/suite.log rc=0 1149s load=17 | 产品缺陷：30 轮强杀里已确认请求零丢失，但领取答复丢失后的一个租约内，Runtime 不按 150 毫秒间隔重试。两个 Runtime 各记下 404 万和 319 万条 claim.failed，单进程一秒最多 39986 条，日志各超过 700 MB。修复见 82797376c，crash 用例新增每秒失败领取不超过 20 次的检查 |
| AH-08 | 1 | 5 | 旧主库、旧 Control、旧出口恢复连接后不能写入和派发 | `-B tests/entrypoints/runtime_takeover.py --host; -B tests/entrypoints/runtime_failover.py stale` | `82797376c` | 2026-12-30 | 通过 | takeover-1 + failover-rest-1 ， $E/cluster/runs/takeover-1 rc=0 84s |  |
| AH-07 | 2 | 5 | 切换期间领取失败按间隔重试，已确认请求零丢失（6 轮复验） | `-B tests/entrypoints/runtime_failover.py crash --rounds 6` | `82797376c` | 2026-12-30 | 修复后通过 | failover-crash6-1 ， $E/cluster/runs/failover-crash6-1 rc=0 585s |  |
| AH-09 | 1 | 5 | 同步备库断开 300 秒，停止确认并告警，恢复后继续 | `-B tests/entrypoints/runtime_failover.py standby` | `82797376c` | 2026-12-30 | 通过 | failover-standby300-1 ， $E/cluster/runs/failover-standby300-1 rc=0 732s |  |
| L0-12 | 1 | 1 | 助手能查找并调用能力 | `assistant_capabilities.py matrix` | `bf06fcd62` | 2026-12-30 | 环境无效 | `$E/L0-12/matrix.log`：系统负载 114，`session.open` 耗时 16 秒 | Q33 |
| L0-10 | 1 | 1 | 权限和沙箱真的生效 | probe_boundaries.py（无网络、只读根目录、越界写被拒）、probe_permission_runtime.py（同一模型在放开与受限两种权限下实测：写入成功与被拒，未批准地址均不可达）、probe_docker_peers.py（两个容器各自的数据和密钥，GLM 真实互发：双向问答、委托验收、明确拒绝） | `36ef22753` | 2026-12-30 | 通过 | $E/entry/out/boundaries.json、permission-4.json；$E/peers/run-6/result.json。run-4、run-5 因探针自身的判据和时序失败，已改探针；提示语缺陷见 Q35 |  |
| L1-04 | 1 | 2 | `engineering.tests/1` · Node、Python 和自定义命令三种项目各跑一次失败和一次成功的测试 · 结果与独立执行一致，测试输出不能伪造结论 | command_tests 五个真实 Docker 用例（Node、Python、项目自定义命令；红、绿、环境错误、中途停止、伪造输出）；D-03、D-05 的 11 份回执在独立容器中重跑核对 | `36ef22753` | 2026-12-30 | 通过 | $E/L1-04/runner2.log（4 个）、runner3.log（1 个，先用 prepare_project_test_runtime.py 建项目镜像）；compare.log：11/11 与独立重跑一致，含红灯 1 通过 8 失败 |  |
| L0-12 | 2 | 1 | 助手能查找并调用能力 | tests/live/assistant_capabilities.py 逐项运行 inventory、chain、drafts、drafts-revoked、ocr、retire、matrix、provider，真实模型 | `36ef22753` | 2026-12-30 | 通过 | /Users/hengliu/devdesk-acceptance/20261230/L0-12/*.log；provider 首次因本机 Ollama 未启动而失败（产品报错清楚），启动后 794 秒通过 |  |
| P0-05 | 1 | 0 | 构建升级测试用的旧版 Host：在临时工作树检出 M5.1 之前的提交，编译后存到 `$E/bin/host-before` | 从 M5.1 之前的提交 17fdf0c89 构建旧版 Host，运行 --help 并记录 SHA-256 | `0b2ecf6ee` | 2026-12-30 | 通过 | `$E/bin/host-before`，SHA-256 d12d05bf4edb…，构建来源见 `$E/cluster/bin/host-before.commit` |  |
| P0-04 | 1 | 0 | 构建 debug 与 release Host、Web Core 和两个领域包，记录 SHA-256。命令为 `./scripts/dev/build.sh` 和 `./scripts/release/package.sh host web sdk software-development domain-onboarding` | dev/build.sh 加 release/package.sh host web sdk 与两个内置领域包，干净工作区 | `347e07aa5` | 2026-12-30 | 通过 | `/Users/hengliu/devdesk-acceptance/20261230/P0-04/`：build.log、package.log、sha256.txt（release Host 9164ec09…，software-development 0.6.114，domain-onboarding 0.5.34） | 此后代码又有修复，收尾 G-06 时按最终提交重建并重记哈希 |
| L0-07 | 1 | 1 | 89 个工具都能调用 | tool_coverage.py 统计四份真实运行数据，另加隔离项目里由主管逐个调用；没有真实成功回执的工具逐项列出依据 | `48fdec133` | 2026-12-30 | 通过 | `/Users/hengliu/devdesk-acceptance/20261230/L0-07-1715.json`：81 个平台工具中 65 个有真实成功回执 | 其余 16 个：agent.message 见 L0-10；core.workspace 4 个见 L1-02；git.candidate、publish、advance 是流程内部处理器，不提供给 Agent；entities.patch、workspace.snapshot 没有默认岗位持有，前者由 phase4_l2_capabilities 覆盖。configuration.transfer 4 个被策略拒绝过（主管不能写全局配置，设计如此），workflow.execution.reconcile 按预期拒绝过，workflow.delegation.withdraw 没有真实调用；这 6 个的成功路径只由集成或单元测试覆盖，R 阶段再补真实回执 |
| O-05 | 1 | 3 | 留验没有泄漏 | holdout_leak.py full-1：在研发项目的数据库、工具记录、会话、文件和仓库全部提交（145962 处）中搜索两份留验样本的文件名、摘要、内容和三个编号，均无命中；公开样例 A 能找到，说明搜索有效 | `4ae078ddb` | 2026-12-30 | 通过 | /Users/hengliu/devdesk-acceptance/20261230/O-05.json |  |
| O-03 | 1 | 3 | 业务结果正确 | 独立程序核对平台办结的首单，再用两份留验、混合两张和无效日期各提交一单：逐字段对比出题真值，并下载 Excel 用 openpyxl 回读。字段 40/40 正确，序号、状态、文件名和表格都与申请一致，低置信值有标记；拒绝不占号。但拒绝原因是“[C2] 点检日期不是有效日期：2026-02-30”，申请和已签契约都要求逐字为“点检日期不是有效日期” | `e4e4544d8` | 2026-12-30 | 失败 | /Users/hengliu/devdesk-acceptance/20261230/onboarding/O-01-{first-order,H1,H2,reject,second}.json | Q63 |
| O-04 | 1 | 3 | 委托双方分工正确 | 读取收发双方数据库：原委托和返修委托两侧保存的验收标准摘要相同；两次交付都带平台签发的试装回执（正例、反例、回归）。返修委托写明原委托号、已签条款、不符证据、缺失场景和放行判据，补测后验收通过。第三轮退回是平台没有列出回执（Q62），由我以操作员身份说明，不是研发缺陷 | `e4e4544d8` | 2026-12-30 | 通过 | /Users/hengliu/devdesk-acceptance/20261230/O-04.txt；/Users/hengliu/devdesk-acceptance/20261230/O-01-watch.log |  |
| 6-5 | 1 | 5 | 该重试的重试，不该重试的不重试 | runtime_failures、runtime_continuity、runtime_backlog 三套：技术故障自动重试并恢复，业务拒绝一次结束，结果不明先核对；共 50 个请求全部办结。continuity 扫描报的一条 I3 出自用例故意清掉租约，不是产品行为 | `9fa2b337d` | 2026-12-30 | 通过 | /Users/hengliu/devdesk-acceptance/20261230/cluster/runs/{failures-1,continuity-1,backlog-1} |  |
| 6-8 | 1 | 5 | 生产环境能调用 L1 | 集群用本机 GLM-OCR 办结同一个点检包，交互与静默两单各 8 个字段正确，文件与开发 Host 逐字节相同；外部识别方只在授权后调用，12 批授权请求各记一次；超预算、锁定、越界、质量不足、占用、已撤权六种情形都不外发 | `9fa2b337d` | 2026-12-30 | 通过 | /Users/hengliu/devdesk-acceptance/20261230/cluster/runs/{inspection-providers-1,inspection-both-2,tools-1} |  |
| O-01 | 1 | 3 | 调度 Agent 能独立完成全部流程 | agent_auto、静默审批，2026-12-30 00:53 提交，18:20:34 办结。访谈、领域定义、两次委托研发、三轮验收、发布、首单和交接全部完成，结果见 O-03 至 O-05。未满足的是“没有人工流程命令”：共 12 次操作。研发侧 7 次批准或输入、1 次确认是为当时的平台缺陷解围，均已修复；接入侧 2 次说明 Q62 的回执情况；2 次是 18:18 按用户要求把主管和执行岗位换成 Codex + GPT-6.2 Sol，最后的交接由新模型完成。计划外重启 0 次。自主完成需在修复后的版本上另行证明 | `c79655666` | 2026-12-30 | 失败 | /Users/hengliu/devdesk-acceptance/20261230/O-01-verdict.md；/Users/hengliu/devdesk-acceptance/20261230/O-01-run.jsonl；/Users/hengliu/devdesk-acceptance/20261230/O-01-watch.log | Q24、Q28、Q34、Q37、Q40、Q41、Q43、Q47、Q51、Q55、Q57、Q61、Q62、Q63 |
| O-03 | 2 | 3 | 业务结果正确 | 在 field-2 交付的点检日报 v2 上，用没有参与开发的图下五单：H3 静默、H4 静默、B+H3 两图交互、无效日期、同日第二单 | `12ed25fc2` | 2026-12-30 | 修复后通过 | onboarding/O-03-*.json；4 份工作簿 45 格与原图逐格一致，序号 1、2 连续，拒绝文案与要求逐字相同 | 首次交付的 v1 拒绝文案不符合要求，由 O-01 的修改流程改正 |
| O-01 | 2 | 3 | 调度 Agent 能独立完成全部流程 | field-2：在已交付的点检日报上全自动增加油位并改正拒绝文案，同一流程从 2026-12-30 下午跑到 23:57，不重新发起 | `12ed25fc2` | 2026-12-30 | 失败 | field-2-watch.log、field-2-interventions.md；v2 于 23:52 上线，首单与签署一致，O-03 五单正确；流程内人工答复、批准、继续均为 0 | 最后一步独立交接复核未通过（Q90）；过程中为修复平台缺陷换过 11 次 Host |

## 问题

Q1 至 Q11 的事实见[计划第四节](PLAN.md#四已经发现的疑点)。

### 未处理

| 编号 | 类别 | 范围 | 现象与根因 | 下一步 |
|---|---|---|---|---|
| Q90 | 功能 | 接入 | field-2 最后一步没有通过。签署的设计稿（VAL-03）要求在同一隔离项目按 v1→v2→v1 切换，证明序号续计 1、2、3 并取回历史日报，但流程里没有任何岗位或平台步骤能做这种切换。设计评审放行；交付核对和试装验收都写成“留待后续核验”；交接岗必须逐项给出结论，只能退回 | 设计规范、评审、验收都写明：验收要求必须指明由哪一步产出证据，流程产不出的不能签署，也不能往后留 |
| Q91 | 功能 | 接入 | 新版本已经上线后，交接步骤仍可退回到研发。退回会作废已完成的上线步骤，而补证委托必然被拒：签署稿绑定的是旧包，运行中的已是本流程刚发布的新包。拒绝原因“原包、源码或接收项目已变更”没有指出是哪一项，主管只能停下 | 上线后不再开放退回到上线前的步骤，并说明应重做交接复核或另提修改申请；拒绝时逐项写出不一致的内容 |
| Q11 | 功能 | RSI | RSI 没有完整通过过 | 阶段 5 |
| Q8 | 性能 | 调度 | 调度优化后未做正式压测 | `V-01` |
| Q9 | 性能 | 集群 | 生产吞吐没有随节点数增加 | `W-04` |
| Q27 | 性能 | 调度 | 每个有进行中流程的项目由安全兜底每秒重新评估一次，每轮约 80 毫秒。10 个项目、每项目 4 条流程饱和时，同一项目的流程排队轮流推进，上一步接纳到下一步派发的 P95 为 634–855 毫秒（目标 200 毫秒）；2 个项目时约 140 毫秒。写锁不是原因：`storage_busy` 为 0。空闲时占用 CPU 是另一个问题，见 Q53 | `V-01`、`V-02` 后决定 |
| Q36 | 性能 | 写入 | Agent 流式输出时提交太碎。适配器每 500 ms 合并一次文字，核心对每一批分三次提交：登记观察、写入事件、结清交接。`l0-1` 上 3 个活动会话每个每秒提交 5–9 次，每次约改 20 个 8 KB 页（165 个索引、143 个触发器）。67 分钟写盘 22 GB，而同期新增数据每 15 秒约 30 KB。慢在提交次数和索引，不在写锁 | `V-02` 测出 10 至 200 个会话的写入量和延迟后，再决定是否把纯文字批次合成一次提交 |
| Q45 | 性能 | 写入 | `O-01` 运行时采样：有计划变更在等待时，项目库每提交一次，就把受影响的整棵子流程重新读一遍，每次约 0.1 秒；与 Q36 的文字批次提交叠加，Host 占用一个多核。 | 与 Q36 一起在性能窗口测量后决定；采样见 `perf/idle/full-1b.txt` |

### 已修复

“真实运行复核”为空表示测试已足以证明，不需要另等真实运行。

| 编号 | 根因 | 修复提交 | 怎样证明 | 真实运行复核 |
|---|---|---|---|---|
| Q1 | 能力没有选 Spec，检查也不要求选。讨论会话只加载能力上的 Spec，所以 251 个 Agent 拿不到交付规范 | `5c3b1e66d` | 新检查在旧目录上失败、新目录上通过 |  |
| Q5 | 助手能力没有随检查工具升级 | `5c3b1e66d` | 审计的“旧工具修订”由 31 项变为 0 |  |
| Q7 | 助手目录只把改进接口列为“仅查看”，没有办理路线 | `f510acb40` | 6 个单元测试；Pi 与 DSH 真实会话完成查看、等待批准、批准后只改一项 |  |
| Q10 | 上次 138.8 分钟没有步骤在执行：等平台缺陷修复和重启 57.5，主管编写计划 41.3，主管验收和返工 12.0，实际在执行但没有记录 10.5，记录精度内的短间隔 8.2，等委托返回 2.4，提交前 1.1，不明 5.9 | `07fdf77f9`、`b5ba0ead6`、`4026af1b8`、`470a5d0a9`（均在本次验收前） | 用 `step_gaps.py` 对 O-01 的数据库逐段归因（V-06） | 等 O-01 复核 |
| Q12 | 新内核若不再附带管理员旧修订，已发布的软件开发包 0.6.110 无法安装 | `5c3b1e66d` | 旧包测试先失败后通过；用旧数据目录升级启动，新旧修订都在。`check-defaults` 增加防护 |  |
| Q13 | 页面“检查内容样本”走公共配置。领域项目中引用包内 Spec 的交付物都报“配置不存在” | `1ff8d68a4` | Host 用例先失败后通过；真实 Host 上修复前可复现 |  |
| Q14 | 恢复模板目录时丢失同一定义新旧版本的先后关系。出厂目录带两个版本的 Agent 时，恢复报“Agent 修订不可原地修改”。只有测试入口会调用，线上重置不受影响 | `1ff8d68a4` | 原失败用例通过 |  |
| Q15 | `domain_onboarding.py` 写死了分析岗位的旧 Spec 清单，补齐 Spec 后过时 | `67884f4b` | 改为与岗位覆盖表核对，重跑通过 |  |
| Q16 | 平台内核升级后，已发布软件开发包仍绑定管理员 `:1`，承接平台改进时报“项目平台改进岗位没有等价可用组合” | `57d2a74d0` | 6 个 `feature_intake` 用例先失败 2 个后全部通过 |  |
| Q17 | 助手把识别方案写成 `ocr.profile` 这样的整名时，平台静默忽略，操作不进入“等待批准”，会用默认引擎执行。目录提示正是这样写的 | `67884f4b` | 不认识的参数名现在被拒绝并列出可用参数，目录提示改为对象写法；新增 2 个单元用例。首次出现于 `assistant_ocr-3` |  |
| Q18 | `service_handoff.py` 让同一个操作员先复核再签署，平台按职责分离拒绝；`service_races.py` 上传 151 份材料只等 20 秒 | `67884f4b` | 前者改为验证拒绝且请求不变，后者按材料数量等待，重跑通过 |  |
| Q19 | O-02 签完 H1 后停住并不断重试，报“试点来源或组织与原申请不符”。签署前的检查允许外部申请由本机操作员办首单（设计文档也这样写），签署后的关卡却另有一份旧规则 | `972e5c9c6` | 两处改用同一条规则。新用例先失败后通过；重新部署后原请求从原处继续并完成委托 |  |
| Q20 | 两个领域处理器容器在各自的 Host 被强行结束后继续空转近一小时，各占一个多核。生产节点（Podman）启动时会回收，默认的 Docker 方式从不回收 | `67884f4b` | Host 启动时核对运行登记的锁，删除原进程已结束的处理器容器。新用例先失败后通过，并实际删除了其中一个残留容器；另一用途、归属进程仍在的容器不受影响 |  |
| Q21 | 领域接入的每个项目读取 `query.configuration_defaults` 都报“配置不存在: builtin-devdesk-spec-text:1”，软件开发项目正常。目录只保留领域默认值直接依赖的平台条目，没有计入包内记录自己的引用 | `67884f4b` | 依赖起点加上包内记录的引用。新用例先失败后通过；部署后重跑默认组合检查 |  |
| Q22 | 签署人在服务页面批准 H3 的同时，操作员在工作流页面确认了同一张卡片。服务把签字写回时得到 `interaction_closed`，之后无限重试同一条写入：接入流程已经完成，申请却一直是 `running`。答复提问有同样的问题 | `67884f4b` | 卡片已被别处处理时返回已有的 `closed` 回执，处理器重新读取进度。新增单元用例；部署后原申请在 03:20:50 自行完成 |  |
| Q23 | 每个有进行中工作流的 Host 持续占用 0.5 至 1.3 个核。模型每次输出都产生事件，调度随之重跑，每轮把同一个工作流完整解码 3 到 4 次（带冻结计划和摘要计算，过载时每次约 80 毫秒） | `67884f4b` | 解码结果按“存储原值 + 目录快照”保留，原值不同就重新解码。新用例先失败后通过。O-01 的 Host 从约 1.03 个核降到 0.39 个核 |  |
| Q24 | GLM 额度用完时，用 ZCode 的步骤直接记为失败，不像 Pi、DSH 那样登记等待并在恢复后继续（O-01 的 `acceptance` 步骤）。ZCode 在 ACP 上只回一句通用错误 `-32000`，真正的 429、错误码 1308 和恢复时间只写在它自己的日志里，平台没有读 | `67884f4b` | 读取会话内 ZCode 日志中本次进程的 `turn.failed`，不认更早一轮的错误。新用例先失败后通过；下次遇到额度用完时在现场核对 | 等下次额度用完 |
| Q25 | O-02 的 `verify_delivery` 首次提交多一个契约外字段，主管在原会话补正后通过。随后的自动诊断按步骤的当前记录取证，步骤已经修好，失败原因为空，于是错判成“平台校验缺陷” | `67884f4b` | 步骤已不是当时那次执行时，改读它的执行历史。新增单元用例；自动诊断的真实结果在第五阶段核对 |  |
| Q26 | 生产集群的数据库切换期间，Runtime 领取任务失败后不停顿就重试。30 次强杀主库的用例里，单个进程每秒最多失败 15614 次，12 分钟写了 600 MB 以上日志，还占满 CPU。原因是领取的答复丢失后有一个租约时长的“不确定”状态，调度在这段时间跳过了失败后的 150 毫秒间隔，而每次失败又会唤醒调度 | 分支 `acceptance-cluster` | 不确定状态下同样遵守间隔。`runtime_failover.py crash` 新增检查：单进程每秒失败领取不超过 20 次，用旧日志验证过会报错 | 已复验：6 轮强杀主库通过（AH-07 第 2 次） |
| Q28 | O-01 的 `acceptance` 因模型额度失败后，整个流程变为 `failed`，重试前的凭据核对又要求流程“未停止”，于是把完好的受管构建报成“缺失”，禁止重试。责任方写的是平台，但平台没有恢复动作，主管只能一直等待 | `67884f4b` | 新用例先失败后通过；部署后 O-01 从原处继续。现场：07:21 换新 Host 后管理者自行重试验收，未再停住 | 已证明 |
| Q29 | 验收因技术故障失败、同时构建凭据确实缺失时，平台提示“按 upstream_writers 退回”，但列表是空的，主管没有可执行的动作 | `67884f4b` | 原用例扩展到技术故障，先失败后通过。现场：同 Q28，`O-01` 现场证明 | 已证明 |
| Q30 | 远端 `ce5b70814` 有 4 个 CI 作业失败（2026-12-30 用户要求推送前确认修复）。`rust` 的 macOS、Ubuntu 和汇总共 3 个：用例辅助函数写死 `role-team-manager:2`，目录已升到新修订。`quality-pilots` 的 `report`：`claude_code.auth.*` 没有登记归属模块；修好后还会暴露第二处，`permissions/backends/claude/hook.mjs` 不在代码量统计范围内 | `67884f4b` | 本机重跑失败的同一步骤；最终以推送后的 CI 为准 | 等推送后的远端 CI |
| Q31 | 独立评审发现三处：已关闭卡片的回执字段与 SDK 声明不符；转交问题时内容若在等待批准期间改变，会只完成一半；改进类变更没有冻结领域版本 | `67884f4b` | 新用例先失败后通过 | 等复验 |
| Q32 | `F-02` 发现：向 `software-development.intake` 或 `domain-onboarding.intake` 提交后，主管排计划期间流程实例还不存在，取证步骤把它当成参数错误。单子显示“服务步骤未完成，请检查输入及执行记录”，并按 30 秒到 8 分钟退避重试，流程启动后还可能多等几分钟 | `67884f4b` | 排计划期间返回 `planning` 状态，按 15 秒间隔继续查看；计划停下需要处理时一并说明。`lifecycle` 服务本来就这样处理。现场：08:02 `l0-1` 的接入单由 `not_found` 变为 planning，显示“等待 H1 需求确认” | 已证明 |
| Q34 | `F-02` 发现：主管用 `plan_edits` 修改被拒的计划时，只要有一次漏写 `refused_call`，平台就让它以那次失败的提交为基础继续改，而那次提交里没有计划。之后的修改即使完全照平台提示填写也必然被拒，三次后主管暂停，只能由人接管 | `67884f4b` | 平台改为指向最近一份能还原出计划的提交，并说明 `refused_call` 与 `edits` 并列填写。新用例按平台提示重发后通过 | 等 O-01 或后续接入 |
| Q35 | `L0-10` 发现：Agent 之间互发消息时，投递信封里有外层 `message_id` 和内层 `message.message_id` 两个编号，提示语只说“用 message_id 回复”。模型填了内层编号，被拒后也没有得到正确编号，只能反复试 | `67884f4b` | 提示语写明用外层编号；拒绝信息直接给出应填的编号。以两个模型跨容器互发的探针复验 | 等复验 |
| Q37 | `O-01` 发现：验收步骤的报告类型只能写“通过”，不通过时规则要求用 `needs_manager` 上报。平台认定反证时却排除所有评审步骤的结论，而验收步骤自身也是评审步骤；平台还只认最早通过的那次评审，它不覆盖 `implement`。管理者照要求补交报告、引用完整编号后仍被拒，接入无法退回工程岗 | `67884f4b` | 没交出报告就上报缺陷的评审步骤按独立复核计，并计入全部已通过的评审。新用例重现两次评审通过、验收只能上报的流程。换新 Host 后以 `O-01` 从原处继续作现场证明。现场：08:01 换新 Host 后平台通知管理者规则已更新，管理者自行把 `implement` 退回，08:03:18 第 2 轮开始，无人工操作 | 已证明 |
| Q39 | `F-02` 发现：`software-development.intake` 和 `domain-onboarding.intake` 把流程的 `failed` 当成最终结果。步骤失败后本可由团队重开，请求却已向外部下单方返回失败，平台随后取消整个流程。实例：工作副本步骤因项目没有接入仓库而失败，补上仓库重试后设计与独立评审都已通过，仍被取消 | `67884f4b` | 只有取消或办结而没有签署时请求才失败；步骤失败时继续等待，进度注明“有步骤没有完成，等待团队处理”。`lifecycle` 服务本来就这样处理。两个新用例先失败后通过。重新下单作现场证明 | 已证明：两个受理服务的真实订单都已办结 |
| Q40 | `O-01` 发现：`software-development.detect-test-entry` 的参数 `path` 要写仓库目录，定义里没有说明；平台 75 个工具的 401 个输入中有 381 个没有说明。经理把测试文件的仓库内路径填了进去，平台按 Host 的当前目录解析相对路径，报“本地仓库路径不可读”。经理据此判定“工具在本环境确定性故障”，没有发现是自己填错；它没有反复重试，提出用固定测试配方绕过，经人工批准后继续（自动修订边界不允许删节点和写常量） | `1fe906702` | `repository_folder`：相对路径直接拒绝，说明应写仓库目录的绝对路径，并带上收到的值；测试 `a_file_inside_the_repository_is_not_taken_for_the_repository` 去掉检查后失败。现场证明：新 Host 上经理凭新报错认出是自己填错参数。 | 已证明 |
| Q41 | `O-01` 发现：自动规划的流程，任何人的计划变更都按“自动修订只能增补”检查。经理请求人批准一份删除步骤的变更，请求被受理并获批准，执行时仍被同一规则拒绝；预演也被拒，经理拿不到执行所需的 `preview_hash`。计划里工具步骤的固定参数写错时没有任何出路 | `67884f4b` | 超出自动范围的变更仍可预演，结果标明须由人批准并附可直接提交的批准请求；经人批准的确切变更可以执行，未经批准的仍被拒。人工门、权限、执行身份、输入和“须有新依据”不放宽。请求批准时先核对变更能否执行。`a_person_may_approve_the_exact_change_a_manager_cannot_make_alone`、`an_approval_covers_a_removed_step_but_never_wider_access` | 等 O-01 的变更生效 |
| Q42 | 归档清理空目录时，Docker Desktop 给挂载过的目录留下“禁止删除”的 ACL，`rmdir` 返回 EACCES，整个调度阶段报错并反复重试；`l0-1` 上一夜 601 次，这两个项目的历史归档一直没有完成 | `67884f4b` | `remove_empty_directory` 遇到拒绝时保留该空目录、继续清理，与删除工作目录的既有处理一致。`a_protected_empty_directory_does_not_stop_the_cleanup` 去掉修复后失败 |  |
| Q43 | `O-01` 发现：领域工具是只读调用，参数检查就被拒绝时，平台仍把步骤记为“结果未知”；已批准的计划变更要等这些未知结果查清才生效，而变更期间其他操作一律不可用，经理只能等待，两边互相等。 | `67884f4b` | 只读调用无论在哪一步被拒绝，都记为“未产生影响”；计划变更自己逐个核对受影响的未知步骤，核对不了的才显示为需要人处理。测试 `a_refused_domain_read_is_known_to_have_changed_nothing`、`a_pending_plan_change_settles_unknown_steps_itself`，修复前都失败 | 等 O-01 的变更生效 |
| Q44 | 写 Q43 的测试时发现：流程正文有写错的字段时，`workflow.create` 报“未知配置命令”，看不出哪里错。 | `67884f4b` | 改为 `invalid_workflow` 并给出解析错误。测试 `a_workflow_with_a_wrong_field_is_refused_for_that_field`，修复前失败 |  |
| Q46 | 平台 401 个工具输入参数中有 381 个没有说明。统计全部真实运行的失败调用后，因缺说明而填错的只有 `software-development.detect-test-entry` 的 `path`（先后填成仓库内的文件、容器内的 `/work`，共 20 多次）；其他失败是业务规则拒绝，与参数说明无关，所以当时只改这一个工具。这个结论偏窄：业务规则拒绝里也有一部分是工具说明没写清前提，见 Q70 | `f362a6bd3` | 工具出 v3，写明 `path` 和 `revision` 该填什么；仓库预检流程随之出 v3，已发布的 v2 保留。`check-defaults`、`check-docs` 通过 | 等新会话使用 v3 |
| Q47 | 流程长时间停住，多数出于两类原因：失败原因或影响记错；步骤需要处理，但没有任何一方有可用的操作。Q22、Q28、Q29、Q32、Q34、Q37、Q39、Q41、Q43 都是逐个发现的同类缺陷（2026-12-30 用户要求彻底修复） | `b0f574542` | 三处根因：①每个等待都要写明由谁结束，写不出的由平台在 15 秒、60 秒后复查，不消耗模型轮次，仍无变化就停下并通知负责人，所以以后新增的状态漏写也不会无声停住；②工具失败按调用记录的实际影响和原因记账，外部工具写在回执里的原因不再丢失；③已批准的计划变更被无关步骤的更新抢先时重试，不再作废（部署 Q43 后在 `O-01` 上发现）。新增 5 个用例，相关 6 组套件 546 项通过 | 等 O-01 |
| Q48 | RSI 合入时移交：未登录 Codex 时，提案阶段会等待并说明原因，交付后的反馈阶段却直接启动并失败 | `e4838fc2` | 两个阶段共用同一等待判断。`verify_release_cycle` 在反馈前退出登录，请求停在 `notifying` 并显示 `waiting_credentials`，登录后继续完成 | 等 R-04 |
| Q49 | RSI 合入时移交：转交问题分两步，接收项目受理后来源问题没来得及记录、内容又变了时，重试报“已按不同材料接收”，这条问题再也转交不出去 | `e4838fc2` | 同一问题同一轮次以第一次受理的内容为准：再次转交返回原请求和当时的摘要，来源据此记录，新内容不算已受理。接收方、管家助手和页面的用例都覆盖 |  |
| Q51 | `O-01` 发现：经理请人批准一份计划变更，人答复之前另一个步骤有了结果，预演哈希随之改变。用原内容提交报“预演已过期”，用新预演提交报“签署不属于该确切请求”，只能再请人批准一次；同一份变更请求了三次。并行步骤多的流程里，批准几乎总会过期。返工的批准有同样的问题 | `e07bf3d21` | 请求里记下变更会做什么、会丢弃哪些步骤的工作，使用批准时核对这两项，不再比较整个流程的哈希。无关步骤推进时批准仍有效；受影响的步骤在批准后有了新结果，或内容改动一个字，都会被拒并说明原因。计划变更和返工的新用例先失败后通过 | `full-1` 2026-12-30 14:43：同一份批准在其他步骤推进后仍有效，变更一次应用成功 |
| Q52 | Host 在一次诊断进行时停止，诊断步骤留在“结果未知”。诊断没有经理，由平台直接推进，而平台只把这种状态交给经理处理，所以没人核对也没人重做；页面一直显示“诊断中”，也不让重新诊断。`full-1` 和 `l0-1` 各卡住一条 | `ee087d979` | 没有经理的流程由平台自己先核对再重做，条件是写入者已停、没有未结束的平台调用，次数按步骤自己的重试上限算；一直被打断就结束诊断并允许重新诊断。两条新用例先失败后通过 | 两台 Host 换版后，两条卡住的诊断都由平台接着做完 |
| Q53 | 两个 Host 空闲时各占约 90% 和 39% 的 CPU；有 Agent 运行时超过 100%。源头：项目归档过特性后，读取经过“当前数据加归档”的合并视图，而归档一侧的临时表建表时没写列类型。SQLite 要求视图两侧同名列的类型亲和性一致，才能把编号条件推进去；不一致时，每个按编号的联接都先把整张表抄进临时文件。另外，写入者已停、结果未知的对话轮次没有任何可做的事，却仍算待处理，最快每 75 毫秒重扫一次 | `79069d845`、`778c7eb7f` | 归档一侧按原表声明列类型；取最新事件号不再用聚合。`O-01` 项目的真实数据上，判断流程是否就绪从 79.5 毫秒降到 1.6 毫秒，列出就绪流程从 73.1 降到 2.2 毫秒；`l0-1` 上读一个对话轮次的状态从 78.9 降到 0.01 毫秒。新用例对每张归档表检查按编号查询直接命中，先失败后通过 | 空闲的 `l0-1`：39% → 2%–3%。有 Agent 运行时另有两处原因，见 Q56、Q58 |
| Q54 | Host 持续以每秒 52 MB 写盘。容器启动慢与此无关，见 Q55。项目恰好归档过一个特性时，列出经理、会话或历史之前会先把整个项目库复制成一份“归档缓存”（120 MB 数据加 73 MB 日志）；缓存标识含最新事件号，项目每提交一次就作废重建。其余写入来自 Q53 的临时表 | `778c7eb7f` | 只有按编号打开归档的工作项时才建缓存，列整个项目走合并视图。用例扩展到经理、会话和历史三种列表 | 每秒写盘 52 MB → 0.5 MB（`full-1`）和 1.6 MB（`l0-1`，有 Agent 运行） |
| Q55 | 启动一个容器要几秒到近一分钟，`O-01` 的两个测试步骤因此超时。源头：Docker Desktop 为每个挂载过的路径长期保留句柄，容器正常删除也不释放，每次启动容器都要逐一处理；而平台给每个领域 worker 新写两个临时文件再挂进去，路径从不重复，半天积累约 1750 个（占其 2.4 万个句柄的绝大部分）。检查时还发现释放机制的漏洞：进程被杀或删除超时后，运行登记和 `Created` 状态的容器无人补收（积了 2187 份登记）；清扫只在启动时做一次且只管 worker；挂载检查、草稿工具的容器没有登记；隔离网络、数据目录已删除的会话和测试容器无人清理 | `363a703a4` | 对照实验：6 个容器共挂一个文件只多 2 个句柄，各挂一个文件多 12 个，删除后都不减。处理器文件改为按内容命名并共用；一次性容器全部登记，登记保留到确认容器已删；启动时及每 5 分钟由任一进程补做清理。真实 Docker 用例：在启动过程的 7 个时刻杀掉客户端，不留容器和登记；一次清扫把 2187 份登记收到只剩在用的 | 启动容器中位 28.8 秒 → 0.18 秒，运行 1 小时后负载 30 时仍为 0.17–0.31 秒；运行登记 2187 → 3 份。`O-01` 的 5 个隔离测试步骤各用 5–19 秒，此前超时 |
| Q56 | Q53 修完后，有 Agent 运行的 Host 仍占用约 1 个核，采样里约三分之二的时间花在重新编译 SQL 语句上。源头有两处：连接池每次读取都切换 `query_only`，而 SQLite 在这条指令后会让该连接上所有已编译的语句失效；有步骤运行时，归档过特性的项目每次读取还要删建临时视图和临时表，效果相同 | `c6b112e5a` | 只读连接本来就以只读方式打开，去掉切换；运行中的行写进常驻的临时表，随读取事务回滚，不再改表结构。用例核对语句的重编译次数在反复读取时不增长，先失败后通过，归档过和没归档过的项目各一遍 | 真实 Host 采样中重编译占比由约 83% 的一个核降到采不到（与 Q58 一起） |
| Q57 | `O-01` 的 5 份 D3 独立测试在隔离测试容器里全部报 `ERR_MODULE_NOT_FOUND`，评审两次退回，经理只能安排返工，让测试自带一份运行器。编写规则告诉作者“测试命令会提供 SDK 测试模块”，平台却只在命令里有 `tests/package.test.mjs` 时才挂载，领域包自己写的测试拿不到 | `363a703a4` | 领域包的每条测试都挂载同一组只读的 SDK 测试模块。用被退回的那个提交在同一测试镜像里离线运行：不挂载时 5 个文件全部失败，挂载后 36 条全部通过 | 等后续流程的自带测试 |
| Q58 | 换版后空闲的 Host 降到 2%，但经理等委托或运行时仍占 1.6–3 个核。源头有两处：（1）等委托结果的经理总被视为“待检查”，而经理阶段没有间隔下限，一结束就被重新安排，两个项目分别每秒空跑 18 次和 25 次，连带每秒近 40 次调度；（2）语句把参数和部分索引用到的列（如 `type`、状态）比较时，SQLite 会参考绑定值选索引，此后每次绑定都重新编译 | `a9e5d0e61` | 经理阶段与工作流、分段、驱动阶段用同一条规则：没有新提交就等 1 秒兜底。连接打开“查询计划稳定”选项，规划时不看绑定值；唯一依赖该行为的命令查询把类型写成常量。真实数据上重编译由 20/20 降到 0/20，用例含未开选项的对照 | `full-1` 无 Agent 时 160%–300% → 21%–30%，余下部分见 Q59；`l0-1` 有 Agent 运行时 27% |
| Q59 | Q58 之后 `full-1` 没有 Agent 时仍占约 30% 的一个核。三处源头：一是 `until: "workflow"` 不包括请求发起的调用，接入服务只好每 8 秒轮询一次返修进展，同一请求空走了 1 万多步、写了 2 万多条进度；二是请求保留受理时的旧版包，平台每一步都把整个 ZIP 解压、校验两遍；三是进行中的委托每秒完整重读接收方流程、经理和签署契约，双方没有变化也照读 | `fc0b3c3e4` | 等待把调用的公开状态算进来，五个服务的处理器改用它；旧版包按摘要缓存；委托在收发两侧和入口都没变时跳过，每 15 秒至少完整核对一次。用例覆盖：子调用的内部记账不唤醒，进展和结束唤醒，回执之后的更新不丢；每一项读取内容变化都恰好多核对一次 | `full-1` 有 Agent 时多数 25%–48%（Q58 之前 128%–300%），软件流程结束后归档历史的一两分钟升到 85%–112%，随后回落；采样中不再有解压包的开销；`l0-1` 空闲 1%–4%。`full-1` 上的接入请求沿用旧处理器，仍每 8 秒走一步，新请求才不轮询。`full-1` 完全空闲时 11%–12%（17:35 实测，仍含旧处理器的轮询） |
| Q60 | 连接仓库时，指定的分支不存在只报通用错误，看不出是哪个仓库、缺哪条分支 | `347e07aa5` | 错误写明仓库和分支，并提示核对名称或先建分支；`revision_exports` 用例断言 | 未在真实仓库上重试 |
| Q61 | `O-01` 工程复核的内容完成，但模型把结果写在 `outputs` 之外。平台要求按 `/outputs/<端口>` 补正，模型照做后仍被拒绝：合并要求父对象已存在，而缺的正是 `outputs`。步骤因此失败一次，经理续接原会话后通过 | `a725f067d` | 补正路径指向 `/outputs/` 且原回复没有该对象时先补上，其余路径仍须有父对象；用例覆盖缺少和类型不对两种 | 等下次换版后观察 |
| Q62 | `O-01` 第 2 轮验收判不通过：签署条款要求边界、多文件、空结果等场景有独立测试回执，研发侧已由平台执行并封存五份（36/36 通过），但接入侧的候选只带研发产品意见的遗留事项，不带已用什么回执关闭了返修缺陷。验收岗看不到回执，经理又把工程岗退回去“折入回执”，而工程岗做不到 | `e14525e5a` | 返修候选的未决清单多一项返修核对：缺陷原文，平台执行的每份回执的结果、文件、提交和执行号，以及研发产品意见。只采信平台产出的回执。用例覆盖有回执和没有回执两种 | `O-01` 第 3 轮构建的候选列出五份回执共 36 项。期间我以操作员身份向经理说明了原因，经理没有重复委托 |
| Q63 | `O-03` 发现：申请和已签契约都写着“对外原因逐字为「点检日期不是有效日期」”，交付的服务却返回“[C2] 点检日期不是有效日期：2026-02-30”。试装按“包含签署短语”核对，好让服务补充行号等内容，但用例无法声明“必须逐字相同”，于是设计、研发和两次验收都放行 | `c506cb223` | 反例新增可选的 `reason_exact`。接入侧签收和 SDK 试装读同一张用例表，两边判定一致；研发侧的必测项写明“拒绝原因逐字等于”；架构师技能、规格和评审人技能写明何时使用。接入包升到 0.5.36（onboarding:22） | 已交付的服务由 `D-06` 的修改申请更正，届时复核 `O-03` |
| Q64 | `D-06` 发现：修改已上线的服务时，设计岗拿到的原包基线删掉了服务的 `operations`、`materials`、`resources`、`dependencies`。设计规则要求沿用同一个 `type_ref`，设计岗却看不到现网用的是哪个，只能停下来问；猜错就会让已有序号接不上 | `75dea7cb` | 基线保留这四项，只去掉内部的 `handler`。现场复现：`field-1` 冻结的基线里没有这四项。用例 `the_baseline_of_a_change_states_what_the_service_already_reads_and_keeps` | 等重新提交的 `D-06` |
| Q65 | 「系统改进」只能把转交过的问题标为已上线。人直接在源码修好的问题一直停在“已归类”，选“不处理”又与事实不符（2026-12-30 用户要求标记） | `75dea7cb` | `deployed` 也接受没有转交的问题，须写明版本或提交，同因的问题一起标记，复发自动重新打开；页面增加「标记为已修复」。现场复现：旧版回答“问题没有正在进行的修复”。用例 `a_finding_corrected_outside_the_repair_flow_is_marked_with_its_version_and_watched` 和浏览器用例 | 等部署后逐条标记 |
| Q66 | 委托研发时双方引用同一份验收标准，但必测类别 `required_cases` 没有编号，研发侧独立评审不必逐条判定。缺少边界、多文件等测试时，研发把核对写成遗留事项交付，接入侧又按硬条件退回，O-01 因此多次返工 | `04f1b3b7a` | 每个类别编号 `T1` 起，并入 `review_ids`。新规则 E13：任何一条没有判定通过，候选不能离开研发方。研发的逐条结论和平台回归回执随候选交付，接入侧直接引用，不再重跑。工程岗、独立评审、产品验收三份技能写明同一规则。用例 `a_kind_of_test_without_a_passing_verdict_never_leaves_the_implementing_side`、`the_verdict_on_each_kind_of_test_and_its_regressions_travel_with_the_candidate` | 等 field-2 复核 |
| Q67 | 流程并发额度（4）用满时，分派直接报“流程并发额度已满”，步骤要由主管再次分派 | `04f1b3b7a` | 分派请求登记排队，有空位时平台按先后自动启动，沿用原派发决定，跨 Host 重启有效；默认额度提到 8。用例 `a_dispatch_without_a_free_slot_waits_and_starts_by_itself`、`a_queued_dispatch_ends_with_its_workflow` | 等 field-2 复核 |
| Q68 | 测试工具：模拟网络故障的代理 `Line` 不关闭已结束的连接。分布式事务竞态用例运行约 10 分钟后句柄号超过 1024，`select()` 报错，所有节点连不上数据库，用例停住一小时没有结论。产品代码没有问题 | `35effa127` | 连接两端都结束后关闭套接字并移出登记。400 次连接后句柄数由增长 400 变为不增长，静默和断线行为不变 | 等 `saga-races-v1` 重跑 |
| Q33 | 平台把自己读取的版本冲突（`catalog_clock`、`workflow_capacity`、`controller_runtime_events`）直接返回给调用方，调用方没有提供这些版本，也无法修正。`catalog_clock` 只在运行中升级包或改配置时出现，另两种在并行执行时本来就会出现 | `04f1b3b7a` | 流程命令、登记等待和打开会话遇到这类冲突时，平台重新读取后再提交；调用方给出的版本过期仍立即返回。用例 `parallel_dispatches_do_not_fail_on_versions_the_caller_never_stated` | 等 field-2 复核 |
| Q69 | 工具在外部执行期间，流程因为旁边的步骤推进而换了版本，结果保存后不被接纳，调用一直停在待核对。真实记录是流程版本由 23 变为 24，与这一步无关 | `04f1b3b7a` | 只有本流程或上级流程的版本变化，而且步骤仍在执行、没有暂停、计划没变时，平台更新依据后接纳；其他变化照旧拒绝，并写明是哪一项变了。用例 `a_result_is_admitted_when_only_the_workflow_advanced_beside_the_step` | 等 field-2 复核 |
| Q70 | Agent 反复调用失败，因为 14 个工具的说明没写清前提（先读什么、编号从哪里取、哪种情况该用别的工具），部分报错也只说“不行”，不说差什么；调度和软件设计技能缺 7 条对应做法 | `04f1b3b7a` | 14 个工具出新版本，相关报错写明缺少的内容和下一步，技能补上做法。对应 32 条“系统改进”问题；`check-defaults`、`check-docs` 和相关 Rust 用例通过 | 等 field-2 复核 |
| Q71 | 待接纳的产物只有“接纳”一个操作，主管核对后认为不能交给下游时没有办法退回；技能却写着“不接纳时退回返工” | `9d848f634` | 待接纳的 Agent 产物增加退回重做，须写明原因，计入返工额度；评审步骤的结论不能这样重做。用例 `a_result_the_manager_will_not_accept_goes_back_to_its_author` | 等 field-2 复核 |
| Q72 | 主管登记等待时如果还有事项没处理，平台会立刻再唤醒它，同时清掉“连续几轮没有变化”的计数，所以永远停不下来。field-2 在设计稿接纳处每 20 秒空转一次，每次读约 17 万 token | `9d848f63` | 有事项没处理的等待保留计数，按递增间隔再试，第 4 轮停下并写明主管的理由。用例 `waits_that_leave_offered_work_behind_are_bounded_too` | 等 field-2 复核 |
| Q73 | 主管把设计稿里必填的留验用例（S13）当作泄露，拒绝接纳正确的稿件。平台会在交给研发时剥离留验，但技能和接纳入口都没有说明 | `9d848f63` | 接纳入口附上平台已核对的规则结论，并写明留验本来就该在稿件里。技能文字随下一个目录版本补上（已安装的版本不能原地改）。用例 `a_design_says_that_its_private_cases_belong_there` | 等 field-2 复核 |
| Q74 | `material.process` 收到用不上的 `range` 时直接忽略。设计人员想只取封存件的元数据，却拿到了识别出的文字 | `9d848f63` | `range` 只用于 `workbook_read`，其他操作收到就拒绝并说明元数据在材料清单里。用例 `a_range_is_refused_where_nothing_reads_it` | 等 field-2 复核 |
| Q75 | 软件开发包默认配置的管理员岗位仍绑定内核旧版 Agent，目录级联没有更新 `defaults.json` 里对内核的引用 | `9d848f63` | 改为新版，并扫描全部默认配置，没有其他遗漏；5 处测试改为从目录读取版本号 | 不需要 |
| Q76 | field-2 的设计评审连续四轮以 SRC-01 退回：设计稿引用了仓库准备回执的默认分支，但评审步骤没有这份输入，也没有办法读取。作者怎么改都过不了 | `01c184152` | 分派评审时，被审稿件引用的、作者收到过而评审没有的上游产物，连同冻结原值一起放进评审上下文；没有引用的不给。用例 `a_review_can_check_the_upstream_output_that_the_reviewed_result_cites` 正反两种情况通过 | |
| Q77 | 契约规定“有待核才问人”时，图片全部清晰，服务就直接完成。平台试装却因预置的确认没有用到而判失败，正确的服务反而不通过；首单一直允许这种情况 | `01c184152` | 不带更正的确认可以不用到，结果照常逐项核对，凭据记 `unasked`；带更正的答复仍必须被问到。`test_only_a_confirmation_without_changes_may_be_left_over` 与 Host 凭据用例 | |
| Q78 | 设计评审的返工额度是 5 次，第 4 次就被拒。平台把范围重叠的“验收后重做”策略（额度 3）也一起扣了，而验收从未开始；主管看到剩余 2 次，提交却报额度用完 | `01c184152` | 评审退回只扣这条评审自己的策略；没有评审退回时扣已经跑过的评审，都没跑过就扣最近的一道。用例 `a_rejection_uses_only_the_budget_of_the_review_that_gave_it`，相关返工和额度用例 29 项通过 | |
| Q79 | 静默交付的结果页把没有识别出内容（置信度为空）的格画成正常的绿框，而质量政策按“已提示人核对”统计，两边矛盾 | `01c184152` | 结果页把这类格标红并显示“待核”，与质量政策一致。页面用例“结果页提示未识别和低于阈值的格，其余不提示” | |
| Q80 | 平台已保证的两件事（中断后同一请求续办且不重复写入；标准页面的逐格标记）没有写进领域 SDK 规则，设计和评审只能反复要求自造断点和低置信材料来证明 | `01c184152` | 写入 `sdk/domain/rules/authoring.md` 第 3、4 节；编写技能的新修订随下一版目录发布 | |
| Q81 | 正常交付后被评审退回的每一轮都算一次“技术重试”。field-2 的设计步骤 5 轮都正常完成，第 6 轮需要平台答复时额度已显示用完，主管一次也不能恢复；工具说明写的是业务返工与技术重试分开计数 | `11ce1da94` | 已交付产物的历史执行不计入技术重试，失败和中断的照常计入。用例 `a_rejection_uses_only_the_budget_of_the_review_that_gave_it` 增加断言：四轮交付后重试计数为 0 | field-2：22:02 换版后主管自动恢复，前 7 次业务返工不再计数，22:03:16 自动重派设计步骤（R6.2），无人工操作 |
| Q82 | 页面核对由 Host 按契约的 `frontend` 自动打开，设计格式不允许写 `verification.page`。评审只看到试装脚本里的判断，要求设计补上这个写不了的字段 | `11ce1da94` | 写入 `sdk/domain/rules/authoring.md` 第 4 节和试装脚本注释；编写技能随下一版目录发布 | field-2：第 6 轮评审 22:07 通过，不再要求作者填写 `verification.page` |
| Q83 | 步骤获准读取整份产物，却不能只读其中一个字段，`workflow.outputs.read` 报“可读，但不能用 pointer” | `11ce1da94` | 已授权的值包含它的字段，旁边的字段仍不可读。单元用例 `a_granted_value_includes_its_fields_and_nothing_beside_them` | |
| Q84 | 签署稿规范要求 `verification` 与设计稿逐字一致，又写“不得包含留验答案”。签署稿步骤据此停下，主管也认为设计稿泄露。平台会在交给研发时剥离留验，但只在“接纳产物”入口说明过（Q73） | `054ea8622` | 平台在步骤的运行上下文和恢复入口说明：输入稿的留验用例应当保留，禁令只约束本步骤自己写的文字。用例 `a_step_that_copies_the_design_keeps_its_private_cases`。规范措辞随下一个目录版本改正（`onboarding_definition` 规范 v4） | field-2：22:19 换版后主管自动恢复，签署稿步骤 R1.2 自动重派 |
| Q85 | 委托发出后，步骤的产物是“发出回执”，等待接纳。主管以为要等研发交付才能接纳，连续 4 轮不动作后停下。接纳入口只写“已通过完成条件”，没有说明对方的交付由下一步等待 | `d684bab3a` | 接纳入口写明这是发出回执、现在就接纳、下一步由平台在委托签收后启动。用例 `a_stopped_delegation_wakes_its_manager_with_the_reason_and_a_corrected_request` 增加断言 | field-2：22:49 换版后主管自动恢复，22:50:36 接纳发出回执 |
| Q86 | Q69 放宽时去掉了一道原有保护：只看“当前没有暂停、计划没变”，不再核对流程的控制版本。暂停再恢复仍由运行授权检查拦下，没有发现错误接纳的实例。推送前重跑 CI 失败的那组流程用例时发现 | `5525e2a55` | 授予执行时记下本流程和各上级流程的控制版本，有变化就等待核对，并在原因里写明。步骤推进不受影响。用例 `platform_receipt_retains_original_header_control_witness` 先失败后通过 | 不需要 |
| Q87 | 修改已交付的领域包时，平台从 `package.json` 自动识别出回归命令 `npm test`，执行器却拒绝它：领域包模板的 `npm test` 是 `devdesk-domain test .`，执行镜像里没有这个命令，执行器也只认直接的测试运行器。回归连续失败，步骤停住。首次交付时仓库是空的，没有回归，所以没有暴露 | `5525e2a55` | 执行器用仓库自带的 SDK（核对 SHA-256）真正运行领域包测试。用例 `test_a_domain_package_runs_with_the_sdk_of_its_repository`；另用同一镜像、同样的只读无网络沙箱跑真实候选，34 个用例全部通过 | field-2：23:01 换版后回归自动重跑并通过，流程继续到合并请求 |
| Q88 | 修改已交付的服务时，`build` 被拒绝：“同包还有未授权的项目，不能安全切换”，而包下其实只有一个项目。流程把申请标题（“点检日报增加油位”）当成了要切换的项目名，平台按名称找不到试点项目；报错也没有说出是哪个项目。首次交付时项目用申请标题新建，所以没有暴露 | `3e1e423e1` | 服务切换本来就要求包下只有一个项目，改由平台直接选这个项目，候选里记它自己的名称；有多个项目时报错逐个列出名称。用例 `a_service_change_targets_the_project_that_runs_it_not_the_request_title` | field-2：换版后同一流程的 `build` 重试一次即完成 |
| Q89 | 平台缺陷修复并换版后，主管被唤醒，却仍不能重试被旧版本误拒的步骤：平台认定“参数没变，再试也是同样结果”，没有考虑作判断的程序已经换了。通知说“现在可能可以继续”，重试守卫却仍按旧结论拒绝，流程只能等人 | `52919f0ea`、`12ed25fc2` | 在当前 Host 启动之前被拒绝、且核实未生效的步骤和工具调用，可以按原参数再验证一次；当前 Host 自己拒绝的仍不能重复，技术重试额度照旧。用例 `a_tool_step_refused_before_this_host_started_may_run_again` | field-2：第一次换版仍未开放重试（该失败记录没有结束时间，用例没有覆盖），补上后主管自行重试并完成 |

### 不是缺陷或设计如此

| 编号 | 结论 | 说明 | 提交 | 依据 |
|---|---|---|---|---|
| Q2 | 不是缺陷，已改页面 | 该项表示“能为别的对象提出改进方案”，软件开发由专职 Agent 承担。日常岗位的工作方法按“继承内核”改进 | `5c3b1e66d` | 源码 `agent_rsi.rs`、`personal.rs`；页面改为“不提出改进方案”并附说明。浏览器用例在 G-05 执行 |
| Q3 | 不是缺陷 | 旧修订供当时已冻结的计划使用，新计划选不到 |  | 有单元测试约束，审计里登记为例外 |
| Q4 | 不是缺陷 | `capability_ref` 是新建 Agent 时的初始选择，与同文件的模型、Harness 一致。流程执行只读岗位绑定 |  | 查过全部读取方，审计里登记为例外 |
| Q6 | 设计如此，列为建议 | 代码评审要求不同岗位、独立会话和只读权限，没有要求换模型。改进评审要求不同模型族，或由人确认采用（`evaluation.rs`） |  | 评审与开发同用 GLM 5.3 Flash，存在共同盲区，建议在报告中提出 |
| Q50 | 不是缺陷 | RSI 会话报告 SDK 用例“v3 独立脚本在无 SDK 环境变量时构建纯服务包”找不到 `attrs==26.1.0`。该版本在 PyPI 上存在；本机用 Python 3.13 和系统默认 Python 各跑一次都通过 |  | 当时的网络或索引问题，2026-12-30 12:2x 复跑 |
| Q38 | 设计如此，列为建议 | `F-02`：接入单的访谈向申请人提问后，从外部下单的一方用 `service.get` 看不到有待答问题，阶段仍是“等待 H1 需求确认”。服务回执只反映已签署的里程碑，问答在团队主管页办理 | — | 建议在进度里注明“团队在等申请人答复”，答复仍走原入口 |

## 等待你提供

| 编号 | 内容 | 影响的用例 | 状态 |
|---|---|---|---|
| U1–U4 | 见[计划第一节](PLAN.md#一需要你提供的内容) | 全部 | 2026-12-30 已同意按计划执行 |
| U5–U9 | 可选项 | L0-09、L1-06、6-11、性能判定 | 2026-12-30 答复：按默认处理。U5–U8 相关用例记“未验证”，U9 按建议目标判定 |
