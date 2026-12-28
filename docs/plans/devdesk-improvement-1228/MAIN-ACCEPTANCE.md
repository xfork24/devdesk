# 合入 main 后的联合验收

2026-12-29，在本地 main 的 `66ec704fe` 起跑。macOS arm64，Node 24.13.0、Python 3.12.14、Rust 1.99.1、Docker Desktop。原始调试日志位于本机 `target/acceptance-1229/66ec704fee8f/`，下文记为 A。隔离服务使用合成业务数据和独立测试账本。真实商户、额外付费和代签均不在授权范围内。

## 合入后发现

| 入口 | 复现与修正 | 复查 |
|---|---|---|
| 运行时 RSI，I | 缺失岗位绑定时工单阻塞，发布反馈却仅在终态写入。旧工单先用旧 Host 触发，再由新版按同协议、同绑定重试。新阻塞事件与工单同事务入反馈，终态才记实际使用。统一 G 和 I 的隔离角色选择。 | `4acb2b687`，A/manual/I、I-2 保留原失败。I-3 核对责任人、增加一条故障证据、取消无重复、导入研发、隔离回放、候选使用、灰度与回滚。 |
| 自动编排交接 | 测试硬编码了已删除的团队经理修订，改用项目实际角色绑定。 | `bff0e435`，原编排组 289 通过、1 失败，使用 `cargo test --workspace --locked --test orchestration -- decision_principals::standing_handoff_uses_bound_manager_and_tool_contract_in_auto_mode --exact` 复查通过。 |
| 子请求交接 | 父请求已运行时子请求仍可能尚未派出。等三个子请求全部有 ID 后取消，归档核对同一批 ID 和状态。 | A/suites/children 原失败，A/manual/children2 整组通过。 |
| 行业包撤销 | 调度进度变化与已签产物的重复决定探测并发。刷新后核对原计划、签署 ID、输出。必须命中已确认拒绝，或已完成且同一签署无法再次接纳。 | A/post、post2 原失败，短例 A/short2 和完整 A/post3 通过，包括逐级撤销、重启、回退、留出样本、升级和权限不足。 |
| 集群浏览器 | 已增加审批修订号和退回责任人，预期遗漏。 | A/post4 第 5、17 项，A/manual/cluster 两文件共 18 项复查通过。 |
| 同修订异文 | 旧用例把同一个来源修订换内容视为成功。改为要求拒绝，批量采用不留下部分写入，已有内容保持不变。 | `68d4493a`，A/manual/source_revisions 共 17 项通过，观测项另列。 |
| 静默审批 | 正常模式下预检允许静默申请，提交却拒绝。共用受理限制，隔离演练显式声明。 | `8f9d9cb2`，A/manual/host_approval 15 项通过。 |
| 流程变更预演 | 在浏览器为同一 Feature 的两个 Task 切换不同 Standard 时，原审阅人收到“预演已过期”。工作台别名漏掉身份与项目绑定，改为与规范入口共用处理。 | `e67c4b42`，A/manual/alias2 共 6 项通过。另一个操作员复用摘要被拒，修订未递增，原审阅人可提交。 |

## 主链证据

- 点检日报按[第三轮命令](03-production-acceptance/RESULTS.md)在 main 从授权源码 `dbbc1739c` 重建并对照原始包，仅在临时副本调整裁剪区域。A/manual 下 candidate、D、Q、V、dev 和 providers 通过。浏览器更正、签核模拟、服务交接、归档下载、开发与生产 8 个字段及 XLSX 字节一致，重启后无交互单保留草稿。外部包未入库。
- `python3 tests/entrypoints/native_acceptance.py --docker-only` 配合已准备的不可变镜像，A/manual/native 通过 30 项。专用仓库 `xfork24/devdesk-project-1` 的已合并 PR #109 用 `github_resources` 按相同标记找回两次，未新增 PR。G 和 G-e1 使用断网 OCI 角色，覆盖工具、审批、原子回滚、接手、取消、过期与提供方选择。以上不能替代在线订阅模型验证。
- A/manual 下 U、upgraded、states、W、desk、card、trust、builtin、composition-decisions 和 composition-silent 均通过。旧基线为第二轮 Host。演练决定使用一次性身份，不产生正式签收。
- `runtime_objects.py outage --outage 300` 单节点和双节点各离线 300 秒，恢复后步骤 8 秒完成，207 秒清空积压，双方各 10 个对象。`runtime_failover.py standby --gone 300` 两种模式分别 301 秒和 300 秒没有错误确认，恢复后 12.7 秒、16.3 秒恢复确认。见 A/manual/outage300 和 standby300。
- HTTP 清理诊断首次等待退出超过 5 秒。原限制复跑通过，A/post4 的 SSE 退出测量分别为 0.079、0.078 秒。两个计时场景不同。
- 在 A/manual/G-live2、G-live-e1 与 I-live 中，Pi 1.11.0 使用智谱编程订阅的 GLM 5.3 Flash 实际执行。G 和 E1 验证角色接管、真实会话与审批边界，I 验证隔离回放、实际调用、采用后反馈和回退。运行于本机隔离进程和容器，不能推断独立物理机表现。
- A/manual/planted 对主动注入的开发与生产行为差异发出预期错误。`3fa739d2` 的 A/manual/live3 共 156 项通过，A/manual/arch5、docs5、fmt5 均通过。更新独立评审的核对条件后又检查了两轮 P5a 原始回执，包括请求 ID、候选摘要、模型、会话、轮次和 30 个执行 ID。

## 并发、恢复与独立评审复查

- A/suites/races 的两个布局共受理 388 个请求。第一种布局中断 12 次 Runtime 和 7 次 Control，最长等待 1.64 秒。第二种中断 12 次 Runtime 和 5 次 Control，最长等待 1.33 秒。并发不超过 10，通过最终不变量检查。
- A/manual/crash30c 覆盖 30 次故障。1,807 次发起中 1,803 次获得确认，已确认记录零丢失。余下 4 次在停发时状态未知。进一步要求按原键补查并核对全部请求的完成次数和内容。crash30d 在第 15 次准备阶段遇到持续队满，属于未通过。压测端收到 429、503 时也要遵守 Retry-After。
- A/ha-4h 在与其他压力场景共用一台机器时写下 7,696 个首确认，随后有探针等候完成超过 35 秒。未到备库逐项核对，不能据此判定零丢失，也不据此认定已经丢失。保留原始记录和限制，独立复跑。
- 首次真实 Codex 提案成功，但历史试跑脚本未登记独立配对评价，系统按预期阻断采用。复查使用另一模型族、独立会话和只读评审岗位。每轮封存一个原失败、两个新留出任务和两个已有通过例，每侧各跑三次，保存全部 30 次的执行 ID 和回执，不以最后一次替代全量。只采用专用隔离项目中已获授权的流程或方法，不执行任何人工代签。
- A/manual/liverules 153 项通过，doc_check 与 arch_check 通过。第一轮到第四轮的原工作树已移除，分支证据和旧 Host 另存于本机验收目录的 `1229-66ec704fee8f`，保留 79,959 项 SHA-256 清单。远端改进分支仍指向 `66ec704fe`。

### 真实流程改进 P5a

专用仓库 `xfork24/devdesk-project-2`，提交 `fb319c039`，隔离数据集 `p5ab`。以真实 Docker 测试的候选提交为依据。Codex 提案，Dsh 通过智谱编程订阅的只读 GLM 5.3 Flash 会话独立评审。没有使用按量付费接口。两轮的原问题与两个留出任务在基线均为 0/3，在候选均为 3/3。两个既有通过例两侧均为 3/3。每轮 30 个互异执行，核对了评审、采用、实际使用与反馈回执。

1. 真正的仓库回归测试通过后，比较步骤使用了旧缓存，触发改进。第一轮改用当前提交。配对累计耗时 379,863 ms。
2. 在同一项目以讨论触发。按会话、完成轮次和经验快照核对来源。当前记录也可能过期，第二轮改用权威提交。配对累计耗时 529,458 ms。
3. 项目选回原流程并实际重跑，重新读到原来的不匹配结果，首次失败实例仍引用原修订。两轮均使用独立模型族、独立会话及评审回执。仅限上述仓库的流程改进，不代表平台源码发布或正式人工验收。

## 干净检出与归档

A/clean5/source 是本地 main 的干净检出，来源提交见 A/clean5/source.sha（`3fa739d2`）。用同一产品源码编译并经本机脚本签名的发布版 Host、Python 3.13.11 和锁定依赖，运行 `scripts/release/package.sh all` 与 `tests/entrypoints/domain_release_set.py`。构建前后无源码变化。校验了两个仓内包的来源与内容，未配置外部报表仓库的再分发。下列摘要用于本次现场复核，未申请正式发布签名。

```text
ab7df4b981be0e0c1056fb663502d02e82e0890fcfe7cbe505028d9f8eff935d  devdesk-core-host-0.6.0-aarch64-apple-darwin.tar.gz
a5d5491a8526733cd5793bf9feaf49941a7f4acbabd707e27a1aae897fdb49bc  devdesk-core-web-0.6.0.tar.gz
a47ec224ad43836cac03d3dc9d6e96f4c517d3707541c6413db3d84b7ea05ea7  devdesk-domain-sdk-0.6.0.tar.gz
c8a56872000bb4703448de2ffd5b2d26e725d72cf2f6dcfe774e0859663e0a47  domain-onboarding-0.5.30.zip
7515dccbe463a581bc1486a8a0e0a2b6da91afcd63271b02a12e1a0e71af358f  software-development-0.6.108.zip
```

## 合入后的回归

- 工作区 Rust 初跑 2,670 通过、5 失败、83 忽略。逐项追溯到同修订异文旧预期三项、百并发存储等待一项和网关预算一项。A/manual/manual100b 用相同工作区特性和原限时复测百并发通过。A/manual/gateway5 的 8 项覆盖 0、300、999 毫秒不发起连接，以及 1 秒已发出但无答复时结果未知。A/manual/transactionobs 单跑观测通过。
- A/manual/hostfinal5 复查时暴露了调度夹具的额外竞态。第一个项目报错后，另一个项目的轮询可能还占着阶段，导致下一次让出单槽的顺序受测试线程时序影响。仅修改测试夹具，等待整轮结束再汇总错误。A/manual/drain5 的 8 项和 rotated1 至 rotated3 通过，包括两项目不同时间失败仍收齐两个错误的回归。A/manual/hostextras、repairui、exports 另跑材料窗口、上传额度归还、服务账本争用、公开 SDK 构建、真实 UI 提案和本地仓库导出共 9 项通过。
- A/manual/style5 的 Rust 格式、Clippy、前端类型、格式、Lint 和构建通过。调试版 A/post4 共 343 项，334 通过、8 失败、1 性能入口默认跳过。A/manual/cluster、intake3、debugreplay 对应 8 个失败全部复查通过。后者包括正常模式拒绝静默审批、隔离演练与交互式申请、历史会话、MCP 和两项 Task 切换规范。
- A/manual/packaged5 的测试订单在确认前进入退款，A/manual/packaged5b 用相同归档通过。A/manual/release-contracts 前两次在永久删除诊断请求和退出时超时。A/manual/purge5 独立退出 3.68 秒，A/manual/release-contracts3 原限时全组通过，包括生命周期、事件流、HTTP、初始化、模板重置、克隆中断与发布版忽略开发密钥文件。
- 运行时 64 组以 A/suites 为初跑依据。A/manual/reruntime 复核两种布局留存增长、F、registry。A/manual/light5 复核两种订单提升、完整补偿和运行中重启交接。A/manual/continuity-diag 在 60 秒时仍执行第 388 步，无租约丢失。复查沿用 400 步和原时限。跨库委托独立通过后，拆开测试中各独立场景的进程生命周期，仍共用数据库并保留场景内全部并发。A/manual/directory6 整组通过，含配额、商户隔离、本地与跨库委托、告警和迁移。
- A/manual/probe5 在受控阻塞下对比第二轮 Host 的布局一与当前发布版布局二。独立续租分别为 803.7 毫秒、103.71 毫秒。两个版本都支持布局二，这次测量仅描述所测组合。

## 首次推送时的状态

12 月 29 日 07 时 11 分（UTC+8）记录，验收仍在进行。发布版浏览器已完成 241/344 项，工作台两条导航各测 30 次，点击至控件绘制的 P95 均约 32.4 毫秒。数据库故障的 30 轮注入已结束，尚待最终对账。配置漂移检测和节点报告由两个独立的 3 秒任务更新，复测同时要求两笔任务保持排队，并在节点报告中看到不可用状态和配置差异。

技能改进首轮曾因累计用时超预算被拒，第二次 30 个配对执行完成，评审回执缺请求 ID，系统阻止采用。保留失败记录，明确回执五个字段的要求，在全新隔离项目重跑，保持独立评审与原预算。

本次高可用与容量合计限时 1 小时。吞吐覆盖 1、2、4 个执行节点和每节点 1、4 并发，轻量任务每节点 64 笔。存储覆盖独立写与热点冲突，每组 1 轮。高可用取剩余时间，最多 40 分钟，保留外部确认清单、故障注入、同键重放和备库对账。原 4 小时稳定性要求留作专项，不由短测替代。四节点 2.5 倍仅为预生产测量目标。
