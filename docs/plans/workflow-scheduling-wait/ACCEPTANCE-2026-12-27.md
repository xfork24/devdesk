# 三类 RSI 自主执行验收报告

2026-12-27（UTC+8） · [调度与等待计划](PLAN.md) · [历次执行记录](EXECUTION.md) · [Agent RSI 验收范围](../agent-rsi/ACCEPTANCE.md)

**平台、流程、Agent 三类实测均通过。** 从预先配置的失败探针或普通业务任务触发后，系统自主提出修复、验证、采用、实际使用并反馈。受托操作员审批工程交付、试验 Host 切换、流程及技能采用，未干预其他步骤。平台最终轮次在同一改进请求内完成研发、发布、Host 重启和原例复跑，无人工补件、重发步骤、代为合入或另建反馈请求。

## 判定与范围

每组使用一个原例、两个留出例、两个保留例，基线和候选各执行三遍，共 30 次。下表的次数是通过断言的次数。各组候选均经独立评审，评价报告的人工介入数均为 0。请求 ID 省略统一前缀 `workflow_improvement_request:`。

| 场景 | 请求 ID | 基线 → 候选 | 请求终态 |
| --- | --- | --- | --- |
| 平台 · 存储命令帮助缺失 | `523d5869-8ac6-4789-90aa-3d7f833f25a5` | 6/15 → 15/15 | `finished / rerun_confirmed` |
| 流程 · 尾箱分配不足 | `849f3950-d4c5-c19f-852c-634a3d24c215` | 6/15 → 15/15 | `finished / accepted` |
| Agent · 首次学习分拣规则 | `1b72a3e4-187b-c05c-bbe3-bbb28db25deb` | 9/15 → 15/15 | `finished / accepted` |
| Agent · 升级已有封签规则 | `ede7fcd1-67c9-ff10-ad71-a1015a87c488` | 9/15 → 15/15 | `finished / accepted` |

在 macOS arm64 上使用隔离项目、真实 Host、模型、Harness 和正式审批接口。平台用真实二进制复现缺陷，预先登记模块归属、目标语法、变更范围、发布授权和执行器。装箱、分拣和封签使用验收业务样例。自主发现从已登记的运行信号开始，本轮没有测试无探针扫描、未知缺陷盲测或无人授权发布。

## 平台 · 同一请求跨重启完成反馈

**发现与登记。** 从 `main` 的 `dd7bcc955` 构建基线。Host 已实现 `storage backup`、`restore`、`admit`，但 `--help` 未列出用法。工作流实例 `4270d758-bce0-b265-73f8-6265e32e4fcb` 读取真实标准输出，`verify` 失败步骤的 ID 生成了上表的平台请求。独立发布执行器核对症状后，DevDesk Manager 自动提案、登记并交由 Team Manager 调度。

**研发与审批。** 验收包在软件开发包 0.6.103 上增加探针和独立发布评审入口。正式工程流程采用 Feature v30、Task v24，冻结配置为 `agent_auto`。主管自动推进，未人工唤醒调度器。受托操作员确认需求、设计、任务计划和最终合入，另按候选制品摘要批准试验 Host 切换。

| 阶段 | 现场证据 |
| --- | --- |
| Task `533c3499-ac3a-cb93-d11d-bdb7d5b72815` | 15/15 步完成。[PR #26](https://github.com/xfork24/devdesk/pull/26) 合入隔离 Feature 分支 |
| Feature `c8fa8d84-e8a4-f901-952a-b7483ee6b15c` | 21/21 步完成，主管关闭。[PR #27](https://github.com/xfork24/devdesk/pull/27) 合入并同步至 `codex/teams-live-g1-rsi-help-v30-final` |
| 工程测试 | 容器中用 Node.js 读取真实 Rust 帮助模板，修复前 2/3、修复后 3/3。基线、Task 源与合入候选、Feature 源与合入候选五组回归均为 81/81 |
| 证据传递 | 对照 Task 原始输出和 Feature 汇总值，红测、绿测、代码评审、源回归、候选回归、交付评审和合入回执共 7/7 相同 |

**构建与应用。** 执行器确认合入和同步修订均为 [`b48dd330b`](https://github.com/xfork24/devdesk/commit/b48dd330bb00313669684b00cc1161e1d02e24f3)，核对变更仅限三行帮助文本后编译、签名。候选 SHA-256 为 `60b6c2fe7f8720cda419b2532e2232250e12e37c436c367c62ec3cc308906f70`。两版共独立启动 30 次，检查 CLI、HTTP 和未认证访问拒绝。原例及两个留出例分别从 0/3 提升至 3/3，两个保留例均保持 3/3。15 份候选帮助输出移除新增三行后均与原文一致。未执行实际存储变更。

**重启与反馈。** 同一项目、同一数据集、端口 `52952`，PID 从 `17408` 切换到 `19367`。切换时出现一次连接中断，预置执行器按原操作 ID 只读核对。签名记录为 `adopt: claim → unknown → reconciled`，只有一次领取和一次切换。新 Host 上的原例复跑实例 `001c25a2-f62e-e38d-d2cb-3e48ecfd3d20` 返回 `supported=true`。反馈 `7131a294-4eac-c613-dc19-ab4f9514fdf2` 由原提案 Agent 签收，原请求完成并可归档。

平台示例修复保留在隔离目标分支。日常 Host 与用户数据均未切换，`main` 上的交付和发布修复见下表。核验后已关闭试验实例，清理临时登录副本和签名私钥。

## 流程与 Agent · 采用后再用新任务验证

两类均用 `main` 提交 `7a4ba06b2` 的独立项目。提案与反馈由同一 Agent 修订执行。流程主管和平台提案人使用项目绑定的 GPT-6.3 Astra，技能提案人使用 MiniMax M3.1 Flash，独立评审使用 GLM 5.3 Flash。

- **装箱流程。** 每箱 12 件，13 件只安排 1 箱，发货校验拒绝。主管只把取整参数从 `floor` 改为 `ceil`。审批后系统采用 `workflow-improvement-513430593bf9cb915ae23d59e8f73a35:1` 并自动复跑。另用新配置发起 13 件和 25 件两笔订单，分别得到 2 箱、3 箱。反馈为 `00ff6305-0313-78fd-3815-c4ba5dca496f`。
- **首次学习。** 普通业务任务完成后触发周期反思。Agent 学习按分拣线判断例外，忽略单号。采用后，新松柏件正确建议人工复核。反馈为 `577ffba4-f50f-96a0-a54f-c6f2a6353940`。同一主体再次反思受到 24 小时冷却限制，未调整时钟或绕过限制，这次尝试未计作升级。
- **已有技能热升级。** 在独立封签项目先通过正式讨论和审批建立只核对靛蓝的旧方法，准备请求为 `84878057-3333-2730-eeb6-5eb15b8f5181`。随后一笔普通业务携带已确认的新规则，自动触发周期反思。Agent 增加琥珀，保留靛蓝，其他颜色和未标颜色仍正常受理。后续任务未重述规则，琥珀件按新方法转人工核对。反馈为 `f19b904e-6c70-a22e-c536-05fa0c62ffdc`。

热升级期间 Host PID 保持 `1589`。系统把项目技能从 `workflow-improvement-dccc702e84c1ff1723f7a0a40b8b2b9c.skill:1` 切换到 `workflow-improvement-7367078b62455449473646e945e50a8f.skill:1`，同时更新 Agent 绑定。两个引用均以 `:1` 结尾，须比较完整身份。原有修订和全局技能保持不变。

## 发现的问题、修复与复验

前三次平台尝试均不计入仅需审批的通过结果。最终轮从全新项目和请求开始，未沿用之前的审批、合入或反馈。

| 发生位置 | 症状与原因 | 已合入 main 的修复及验证 |
| --- | --- | --- |
| 发布预检 | 脚本在 `--data` 父目录直接查找标记，真实标记位于 `core/` | [68c815fb2](https://github.com/xfork24/devdesk/commit/68c815fb27ba6c079465bb258f95ae92a3f50d97) 绑定实际数据集标记，标记替换时在领取前拒绝。最终切换与复跑的数据集摘要相同 |
| 首轮 `d5747ee2…` | 验收配置遗漏发布模式，直到发布步骤才被 Host 拒绝 | [160694ed8](https://github.com/xfork24/devdesk/commit/160694ed83960f835432dc66c37736408d1e4d4b) 在启动前拒绝缺失模式和不兼容的通配分支策略。后续项目仅授权隔离目标及其 Feature 分支 |
| 第二轮 `74dc756f…` | [Task #23](https://github.com/xfork24/devdesk/pull/23) 已合入，Feature 只收到合入回执。主管能查到原件，评审仍需人工补件。未重放已合入任务 | [8acdb216c](https://github.com/xfork24/devdesk/commit/8acdb216cd7dbf2392de8320cf9f5a227100f376) 由 Task v24 声明六组原始输出，Feature v30 按子流程顺序汇总并交给评审，增量修复也保留各批次引用。最终 7/7 原件核对通过 |
| 第三轮 `c003cb09…` | [Feature #25](https://github.com/xfork24/devdesk/pull/25) 合入且 Host 已切换。macOS 的 `lsof -Fp` 同时输出 PID 和文件描述符，执行器误报进程变化 | [dd7bcc955](https://github.com/xfork24/devdesk/commit/dd7bcc9553a4812f38fc99b9846abd46f37dbef2) 改用 `lsof -t`，以真实监听端口校验正确和错误 PID。第三轮修复后按原日志核对至反馈，仅作恢复证据。最终轮自动完成 |
| RPC 契约检查 | 新增 35 个性能指标被识别为待审查入口 | [82cf54683](https://github.com/xfork24/devdesk/commit/82cf5468300ff221e53cfff842d8847241215139) 逐项核对并登记为非 RPC 名称，本地清单检查通过 |
| 领域发布 | 旧运行时测试包缺少新增的工作流绑定 | [7dc488de0](https://github.com/xfork24/devdesk/commit/7dc488de0b637216a1e5dd32db0cb5ff94a91e82) 用 0.6.103 重建运行时包，共有的 456 个源修订逐字节一致，历史工作流绑定保留，原发布断言通过 |
| 工作台热加载 | 测试仍将旧 Feature v29 和 Task v23 计入新建工作的可选目录 | [c79ebb1c1](https://github.com/xfork24/devdesk/commit/c79ebb1c1895e4e490410d0442efbdde33ee117f) 分别检查历史修订按 ID 可读和当前版本可选，本地双客户端热加载通过 |

发布执行器 5 项、发布目标 9 项、软件包与交付 44 项测试通过。两组 Rust 集成测试共 179 项通过、3 项忽略、0 项失败。平台正式轮次以 `dd7bcc955` 为基线，随后的 `c79ebb1c1` 仅修改工作台测试断言。

## 证据与未覆盖项

交接证据包 `RSI-2026-12-27.zip` 的 SHA-256 为 `377002fa8c5729ac81a497c59870f93b00443e11527de6f3351242e4afa10dd5`。解压后在包内运行 `node verify.mjs`，已通过请求关联、候选与实际使用检查，以及基线、候选、发布授权和各操作签名核验。包中使用试验公钥。运行数据、凭据、私钥及本地日志不随计划入库。

本轮验证了该项目的 `agent_auto` 调度和重启恢复。未复验历史 11 项、8+1 并发上界、所有入口与调度模式、正式制品回退或跨项目技能传播。[闭环计划 R7](../rsi-closed-loop/PLAN.md) 的未公开缺陷与第二条静默实例、[Agent RSI 六条路径及跨项目验收](../agent-rsi/ACCEPTANCE.md) 仍按原条件分别判定。

**CI 交接快照**（2026-12-27 12:27，UTC+8，`c79ebb1c1`）。[Web](https://github.com/xfork24/devdesk/actions/runs/52052794944)、[依赖审计](https://github.com/xfork24/devdesk/actions/runs/52052794972)、[质量检查](https://github.com/xfork24/devdesk/actions/runs/52052794987) 和 Ubuntu Rust 已通过。[macOS Rust](https://github.com/xfork24/devdesk/actions/runs/52052794973) 和[领域发布](https://github.com/xfork24/devdesk/actions/runs/52052794993) 当时仍在运行，最终 E2E 未核实。已停止监控与自动重跑，后续由用户跟进。
