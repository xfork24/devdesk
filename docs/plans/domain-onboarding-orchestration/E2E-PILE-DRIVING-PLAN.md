# 打桩日报端到端验收执行计划（A1 实例）

2026-12-18 · 分支 `restore/cleanup-regressions` · 通过条件以 [ACCEPTANCE.md](ACCEPTANCE.md) 用例 A1 为准 · 执行人 Claude，代业务方答复和签署人工确认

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
顺利时约 3–6 小时；每遇到一个需要修平台的问题，再加 0.5–2 小时。
