# 打桩日报端到端验收执行计划（A1 实例）

2026-12-18 · 2026-12-19 补充第 8–11 节 · 分支 `restore/cleanup-regressions` · 通过条件以 [ACCEPTANCE.md](ACCEPTANCE.md) 用例 A1 为准 · 执行人 Claude，代业务方答复和签署人工确认

## 1. 目标链路

```
申请（文字 + PNG）
 └─ domain-onboarding.onboarding:4（agent_auto，接入项目「CHEC集成」）
     ├─ define  ：prepare_repository / interview ⇄ 追问 / outline / review / definition(H1)
     ├─ develop ：implement ──workflow.delegation.offer──▶ software-development 项目「chec-integration」
     │                              └─ Feature：计划 → Task → 代码/测试 → 合入 → Host 构建受管 ZIP → 回报
     │            verify_delivery ◀── workflow.delegation.adopt
     ├─ trial   ：build（隔离试装）/ acceptance(H2)
     └─ promote ：release(H3) / publish（热上线）/ handover（首单核验）
```

完成判定：根节点 `handover` 交付 `result`；新包已启用；在试点项目用附件图办理首单，得到与第 4 节一致的 Excel；接入侧只有一个根，受托侧只有一个 Feature；回报能追溯到合入提交和受管 ZIP。

观察员规则（来自 ACCEPTANCE.md）：我可以模拟业务问答和有权审批，但不代替主管派发任务、不代写正式产物、不手改执行状态。需要人工代调度才走通的路径，不计为自动调度通过。

## 2. 现状（2026-12-18 23:30 实测）

| 项 | 状态 |
|---|---|
| Host | `devdesk-host --data ./data --port 4317` 在运行（21:25 启动）。Web 只接受 `127.0.0.1`，`localhost` 返回 403 |
| 已启用包 | software-development 0.6.73、domain-onboarding 0.5.3、pile-driving-report（来自 `chec-integration-test` 仓库 0.4.1） |
| 接入项目 | 「CHEC集成」`62360060…`：17:20–18:44 已跑过一次，启动 2 次、接管 2 次、恢复 2 次，只有 3 个协调员会话（`coordinator.pi:2`），没有分析师等岗位的会话 |
| 软件项目 | 「chec-integration」`4ba9582a…`：仓库 `xfork24/chec-integration`，主线只有 `81a09d7 Initial commit`。**没有找到已发布的委托入口 `sdk.domain-package.v1/v2`** |
| 旧包项目 | 「打桩日报」`6e15a5f8…`，属于旧 pile-driving-report 包 |
| 依赖 | Docker 正常；`.env` 中有 MiniMax、GLM、DeepSeek、Ollama、GitHub 凭据；**没有 Codex/OpenAI 凭据**（包默认的协调员、分析师、架构师都绑定 Codex · GPT-6.2）；**没有 `DEVDESK_DOMAIN_SIGN_KEY`**；tesseract 已安装 |
| 附件 | `1.webp`，1014×1500，上传前转成 PNG |

## 2a. 开工前决定（2026-12-18，业务方确认）

1. **数据目录**：新建 `./data-e2e`，只安装 software-development 和 domain-onboarding；重新创建「CHEC集成」「chec-integration」两个项目。原 `./data` 不动。
2. **final penetration**：需求文本按图片改成 **33.5m**，预期值也是 33.5m。
3. **模型**：凡是绑定 Codex + GPT-6.2 的岗位（接入主管、分析师、架构师，以及工程师、复核、测试、运维里的 Codex 变体），一律改用 **Pi Harness + GLM 5.3 Flash**。软件开发包里的 Codex 绑定同样替换。
   - 需要替换的绑定：接入包的 `plan.coordinator`、`role.analyst`、`role.architect`；软件开发包的 `role-analyst`、`role-architect`、`role-team-manager`（这三个目前都是 gpt-6-2-sol）。
   - 接入包已有 `analyst.pi-glm-5-3-flash` 和 `architect.pi-glm-5-3-flash`；**协调员只有 `pi-glm-5-3`（非 Flash）**，需要在目录中新增一个 `plan.coordinator.pi-glm-5-3-flash` 的 Agent 定义（新 identity，从修订 1 开始，不改动旧修订）。软件开发包缺哪些就照此补齐。
   - 替换只写进两个项目的执行配置，不修改包的默认值。如果项目配置无法覆盖，就在包目录新增修订，并在报告中说明。
4. **仓库与签名**：允许 agent 向 `xfork24/chec-integration` 推送分支并合入 main；由我生成一把仅本机使用的测试签名密钥，私钥放在仓库外的私有路径，`.env` 只写引用，Host 信任对应公钥。

## 3. 执行阶段

### 阶段 0：环境准备
1. 用当前分支重新构建 Host、Web Core、software-development 和 domain-onboarding 的 ZIP，记录 Host 提交和两个包的摘要。
2. 按决定 1 准备 `./data-e2e`，用新构建的 Host 在 **4318 端口**单独启动（4317 上现有的 Host 和 `./data` 不受影响），然后安装并启用这两个包。
3. 项目：
   - 接入项目「CHEC集成」：包默认配置 Standard 10 加 `onboarding:4`，岗位绑定按决定 3。
   - 软件项目「chec-integration」：连接 `xfork24/chec-integration`；发布 `sdk.domain-package` 委托入口并允许「CHEC集成」委托；核对绑定的 Feature 工作流修订确实存在（注意 `…:21` 这类指向已删修订的回退引用）。
4. 附件转成 `target/e2e/inputs/pile-record-SB07-19.png`，记录 SHA-256。
5. 写一个只读的监督脚本 `target/e2e/watch.py`：通过 RPC 周期性导出工作流、待办、委托台账的快照。

### 阶段 1：提交申请（Web UI，以申请人身份）
「领域接入 → 新建接入」：新建领域包，事项名「打桩日报」，业务描述用第 4 节的文本，附上 PNG；开发仓库选「复用 `xfork24/chec-integration`」。记录请求号和根编号。

### 阶段 2：需求定义到 H1
- 在「补充与确认」按第 5 节口径答复追问。
- 每轮检查：草稿 D01–D12、contract、verification 是否覆盖九列、三个桩号的顺序、90% 阈值、低分进入人工确认、按批合并、对缩放鲁棒；复核结果的 `missing` 是否为空。
- 签 H1 前，在「领域包定义」逐项核对第 4 节的预期值，有偏差就退回并写明原因。
- 流程要求独立留验时，留验样本与预期答案只放在接入项目，不进入委托。

### 阶段 3：研发委托
- 核对 offer 票据：destination、entry、request_key、修订号、非空 `acceptance`、公开材料，且没有本机路径或密钥。
- 跟踪 Feature：计划审批 → Task → 代码与独立测试 → 源回归和候选回归 → 合入 → Host 构建的 ZIP 与 `catalog.json` 摘要 → 回报。工程侧的人工审批由我代确认。A1 要求至少经历一次研发补问：如果工程侧主动补问，我按第 5 节作答；不会为了凑这一项去人为制造补问。
- 交付物检查：逐值置信度、可配置阈值（默认 90%）、低分值人工确认、每张图一行、按批生成一份 Excel。

### 阶段 4：验收与热上线
- `verify_delivery`：主管核对合入提交、测试和摘要后调用 adopt。
- `build` 与 `acceptance`：在隔离试装中用附件图运行，逐格对比。H2 代签条件：全部一致；或者偏差只出现在应进入人工确认的低分字段，且人工确认后结果正确。
- `release` 与 `publish`：H3 代签前核对目标项目和回退方案；热上线后确认包已启用，Host 不需要重启。
- `handover`：在试点项目用附件图办理首单，复核、下载 Excel、独立回读工作簿，等到交接完成。

### 阶段 5：报告
写 `E2E-PILE-DRIVING-REPORT.md`：时间线；各阶段证据（请求号、根、委托号、合入提交、ZIP 摘要、首单结果）；所有代答；发现的问题与修复；遗留项。

## 4. 业务输入与预期值

需求文本使用业务方原文；第 1 点的 final penetration 按决定 2 改为 33.5m。

附件图的预期行（去掉空格）：

| location of work | pilecap reference | pile ID 1 | pile ID 2 | pile ID 3 | installation load | final penetration | temp comp/blow | set/last 10 blows |
|---|---|---|---|---|---|---|---|---|
| N3D2 | SB07-19 | TTF3-21940 | TTF3-21937 | TTF3-23316 | 2300kN | 33.5m | 21mm | 66mm |

图中桩号后的手写 `(CL)` 不属于 ID。

## 5. 代答口径

| 追问点 | 回答 |
|---|---|
| 输出 | 每个提交批次一个 .xlsx，一个工作表；首行是表头，每张图一行，顺序与上传顺序一致 |
| 三个桩号 | 三列 Pile ID 1/2/3，从上到下；缺失时留空不移位；不含 `(CL)` 等注记 |
| 单位 | 保留单位并去掉空格，统一写成 kN、m、mm |
| 置信度 | 逐值给出；≥90%（含 90%）自动接受，<90% 或无分时人工确认；阈值可按项目配置 |
| 人工确认 | 可以改值或留空，全部确认后才生成正式日报 |
| 重复 | 字节相同的只算一行；同名不同内容的分别保留 |
| 输入 | PNG（JPEG 可选），每批 1–200 张，单张 ≤64 MiB，尺寸和缩放可以不同 |
| 归属日 | 提交时选择，默认当天 |
| 无法识别或非记录表 | 该行进入人工确认，不能静默丢弃 |
| 交付与审批 | 网页上传、网页下载；不另设审批人，提交人复核后生成 |
| OCR 引擎 | 用 Host 已授权的方案，不限厂商，但必须给出逐值置信度 |

超出上表的问题，我按业务常识回答，并在报告中逐条列出，供你事后复核。

## 6. 卡住与修复
- 卡住的判定：步骤超过 `timeout_seconds` 仍无进展；或者协调员连续两轮没有推进；或者出现 failed 或 needs_input，但没有可以答复的问题。
- 处理顺序：先读执行记录、会话和 Host 日志定位根因。能在流程内恢复的（答复、重试、恢复编排）优先这样做。确实是平台或包的缺陷，就改源码、补回归测试、重建 Host 或包，然后在原根上恢复。只有原根确实无法恢复，才重开流程，并在报告里写明原因。
- 禁止：绕过签名或摘要校验、修改已冻结的修订、直接改 SQLite 推进状态。
- 每个修复都记录现象、根因、改动和验证命令。

## 7. 预计耗时
顺利时约 3–6 小时；每遇到一个需要修平台的问题，再加 0.5–2 小时。实测：2026-12-18 夜至 12-19 跑了 18 轮，一轮 1–2 小时，没有走完一次，原因见报告第 3b 节。

---

> 以下第 8–11 节在 2026-12-19 补充，来自 18 轮实测后的复盘。执行情况、问题与修复见 [E2E-PILE-DRIVING-REPORT.md](E2E-PILE-DRIVING-REPORT.md)。

## 8. 实际执行口径（与第 2a、5 节相比的变化）

- 数据目录 `./data-e2e`，Host 端口 4318，`./data` 不动。所有岗位用 Pi Harness + GLM 5.3 Flash（用户授权的替换）。开发仓库 `xfork24/chec-integration`；签名私钥只在 `~/.devdesk-e2e/publisher.ed25519.pem`，不进仓库。
- 两个包的工作流都是 `agent_auto`：调度 Agent 自己动态创建流程，包内 workflow 只作参考。
- 无人值守：我代替用户做人工批准和业务答复。模型自动审批不是问题；缺交付证据由自动交付复核兜住，人工确认补不了证据。
- 代答口径以报告第 4 节为准，与第 5 节的差异：三个桩号拆成 `Pile ID 1/2/3` 三列；四个测量值按带单位的原样文本写入，去掉内部空格，`kn` 统一写成 `kN`，不拆数值列；置信度 ≤ 90% 由提交人在网页逐字段确认，静默模式带「待人工复核」标记写入；归属日取提交日，一次提交一个批次一份 Excel，文件名 `pile-daily-<归属日期>-<批次序号>.xlsx`；批次撤销仅提交人本人、转正式前可撤销。
- 当前绑定（`tests/e2e/pile_driving/configure_projects.py`）：接入协调员 `agent.plan.coordinator.pi-glm-5-3-flash:8`（skill `coordinator:12`）、工程岗 `agent.role.engineer.pi-glm-5-3-flash:4`（skill `engineer:5`）；软件侧团队主管 `agent-team-manager-pi-glm-5-3-flash:10`、开发 `agent-developer-pi-glm-5-3-flash:4`、产品验收 `agent-product-project-manager-pi-glm-5-3-flash:1`。软件项目回归配置：`node_test`，文件 `tests/service.test.mjs`，超时 120 秒。
- 失败后必须从中断点恢复，不重走前置流程：软件侧失败用“重新委托”（同一 `request_key`，修订号加一，请求内容原样沿用）。
- 只做针对性的基本测试，不跑全量和系统测试（太慢）。每个修复先复现、再修、再证明，之后才允许重跑。

## 9. 重要验收文本与数据（已备份到 [e2e-run/](e2e-run/README.md)）

| 内容 | 位置 | 用途 |
|---|---|---|
| 业务原文 | `tests/e2e/pile_driving/submit.py` 的 `REQUEST` | 提交申请的正文，第 1 点按图片取 final penetration 33.5m；末尾的“验收轮次 N”每轮递增，用来避免命中重复 |
| 业务输入图 | `tests/e2e/pile_driving/inputs/pile-record-SB07-19.png` | 手写 RC 打桩记录，预期行见第 4 节 |
| 预期 Excel 行 | 本文第 4 节 | N3D2 / SB07-19 / TTF3-21940 / TTF3-21937 / TTF3-23316 / 2300kN / 33.5m / 21mm / 66mm |
| 代答口径 | 本文第 5 节和报告第 4 节 | 回答访谈追问、签 H1 / H2 / H3 的依据 |
| 各轮申请 | `tests/e2e/pile_driving/logs/request-run*.json` | 第 1–17 轮的请求号和根编号，`tests/e2e/pile_driving/request.json` 是第 18 轮 |
| 项目标识 | `tests/e2e/pile_driving/projects.json` | 接入项目与软件项目的编号 |
| 状态时间线 | 本机 `target/e2e-archive/`（未入库）的 `watch.log`、`swwatch.log`、`watch2.log` | 逐轮看卡在哪一步 |
| 发现记录 | `e2e-run/findings.md`、`e2e-run/findings-snapshot.md` | 早期的逐条发现，完整版在报告里 |
| 脚本 | `tests/e2e/pile_driving/*.py`、`restart_host.sh`、`wait.sh` | 见 `e2e-run/README.md`；使用前整目录复制到 `target/e2e/` |
| 报告 | [E2E-PILE-DRIVING-REPORT.md](E2E-PILE-DRIVING-REPORT.md) | 已修问题、复盘、未覆盖项 |

## 10. 待做工作（按顺序）

**A. 开工前（不满足不得开始新一轮）**
1. 写开工前预检脚本，逐项检查并输出缺什么：软件项目已配置回归且基线测试在远端 `main`；记录的主干头等于远端主干头（不等则由我以人工身份执行 `repository.refresh`）；GitHub 发布策略已写入 `data-e2e/core`；两个项目的服务绑定已启用；两个项目的岗位 Agent 绑定是最新修订；签名密钥与 Host 信任公钥一致；磁盘余量足够；GLM 额度。
2. 确认运行中的 Host 二进制包含当前修复（二进制构建时间晚于最后一次源码改动），并在稳定运行几分钟后重新测 CPU。

**B. 恢复运行 18（不重走前置流程）**
3. 软件侧第 2 修订 `e6fca7ba` 已因 `platform_sync` 失败。用不改内容的请求发第 3 修订，确认新的特性分支从记录的主干头切出且包含基线测试，`baseline_regression` 通过。
4. 软件侧走完：设计、计划、实现、评审、回归、发布、合入；回报给接入侧后依次 `verify_delivery`、`build`、H2、H3、`publish`、`handover`。
5. 核对最终结果：首单 Excel 与第 4 节预期一致；接入侧一个根、受托侧一个 Feature；回报可追溯到合入提交和受管 ZIP。

**C. 尚未修复或未覆盖的平台问题**
6. 旧票 `10dd414f`、`21aa38e7` 仍在“取消中”（需先人工核对软件侧对应流程）；评估是否给运营一个明确的“核对后收口”入口。
7. Host 高 CPU 的残余原因未定位（修复后仍有 110–220%）；`conversation_reads::queued`、`delegation::deliver_pending` 仍是候选。
8. 重新委托没有集成测试；开 PR 重试的 lease 判断里“同父提交”的比较没有真实 git 夹具测试。
9. 评审被签收后返工入口关闭；声明返工策略后 `confirmation_blocked` 的直接返工被拒；自动修订不能改已授权节点的预算和权限（见报告第 3 节）。
10. 重装软件开发包会使接入服务的 7 个依赖绑定失效且没有提示；Host 重启后控制器进入 `needs_reconciliation` 需要接管再恢复。

**D. 各岗位 skill、spec、能力、交付物复审**
11. 按验收反馈逐个复审并更新：分析师、架构师、复核、测试、开发、产品验收；领域包 SDK 编写 skill 绑定到开发者能力；软件调度 Agent 不得把平台运营动作（如主干同步）编进计划。
12. 评审门禁以并行工作 `obligations.rs` 为准，验收时核对：评审 `approve:false` 时流程是否被拦住并进入返工。

**E. 收尾**
13. 清理远端 `xfork24/chec-integration` 里验收留下的候选分支（删除远端分支需要用户确认）。
14. 第一次完整走通并修完问题后，用同样的业务再完整跑一遍，确认修复稳定。

## 11. 通过条件（补充）

- 第 1 节的完成判定全部成立。
- 报告第 3c 节的未覆盖项要么修复要么写明不影响通过的理由。
- 整个过程中没有人工代调度、没有手改状态、没有绕过签名或摘要校验。
