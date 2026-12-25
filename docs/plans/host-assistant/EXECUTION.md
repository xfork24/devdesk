# DevDesk 内置助手 · 开发与验收记录

2026-12-25 · 设计基线 [PLAN.md §7](PLAN.md#7-实施顺序和验收) · 单 Host 试点。方案提交 `33acac5c`，从该提交建立独立工作树 `codex/host-assistant`。贯通目录及执行的提交为 `e74060c5`，带研发登记的两次部署在 `bf9f40e6` 上验证。后续 `4a08e0c2` 和 `af6cf015` 补操作预览、断线处理与拆分规则。`c955cc34` 增加各层计数，并在限制条数前按时间倒序排列操作。各次运行独立记录，不能将多轮结果算成最终版本的一次全量验收。

后续正式环境的进展和未通过项见[正式交付记录](DELIVERY.md)。以下为首轮隔离试点记录。

## 使用与实现

在「工作与待办 → DevDesk 助手」打开全局讨论。安装现有组合或自选兼容的 Harness 和模型见[工具说明](../../kernel/agent-tools.md)。24 个内置绑定共享同一套 Role、Skill、Spec 和通用工具。启用新能力无需修改这些资产。在旧会话使用新目标时，会话的工具锁不变。新配置在新会话生效。

- [会话层](../../../crates/core/src/session/agent_context.rs)校验冻结集成与原始操作员来源。目录查询来自[当前 Host](../../../crates/host/src/assistant/catalog.rs)，返回快照、游标、层级、版本、契约和可用路径。目录按当前身份生成，不把所有 RPC 当成模型工具。对外服务的调用权限仍由原[服务入口](../../../crates/host/src/services/mod.rs)裁定。
- [执行层](../../../crates/host/src/assistant/targets.rs)按接入类型分派。外部 L1 限可信签名、只读、无特权、无附加能力、无需联网与运行租约、具有执行修订和有效 Schema 的平台工具。间接提供者由材料处理入口使用。L2 对外服务须选当前绑定的项目，提交前复核包与依赖。内部操作只允许受托调用。项目文件上传、人工裁决和其他正式流程继续使用原入口。
- [操作记录](../../../crates/host/src/assistant/mod.rs)放在全局讨论的扩展状态中。操作员、会话、Agent 实例与修订共同确定命名空间。待批准操作冻结参数、附件与目标修订。可在 Host 预览中核对，模型不能生成用户授权。同一操作按版本领取一次。原服务回执可以对账，其他未知影响须核对后再处理。跨轮次用新操作号重提相同业务内容不保证语义去重。
- [受控修改](../../../crates/host/src/assistant/release.rs)默认关闭。操作员用[进程外执行器](../../../scripts/release/assistant_pilot.py)的 `authorize` 在私有队列中授权项目、基线、文件片段、配方与可选的项目包摘要。仅试点 Host 配置 `DEVDESK_ASSISTANT_PILOT` 指向该队列。只允许单次替换授权片段中唯一一处文本。授权期 30 分钟。软件研发目标可登记 Feature，并用 `predecessor` 建立依赖。领域包仍负责启动、签署与交付。
- 外部审批方须核对整个请求和代码差异，向 `Request.claim` 传入获批摘要。执行器检出独立工作树、检查并提交。部署由外部 `adopt` 驱动，调用方提供受信的制品核验、切换、实测和恢复程序。试点脚本展示这些回调，使用临时签名和固定预期，不能直接用于生产审批。候选与基线不能并发写同一数据集。

## 实测证据

| 阶段 | 结果与核对依据 |
|---|---|
| P1 资产与配置 | 空领域新建两套 Capability 和 Agent。Pi managed:2 的 Agent 为 `335555f4-c35d-4a54-b84f-5869451d20b9:1`，DSH multi-provider:3 为 `3f1babae-b1cb-4f4c-8873-837bc7c635d7:1`。均派发至 GLM 5.3 Flash:1，绑定修订与实际工具一致。Pi 与不兼容的 GPT 组合返回 blocked。DSH + DeepSeek Flash 首轮触发额度限制，未计为通过。浏览器实测空领域打开、切换与关闭 |
| P2 直接能力 | 新签名的海上里程换算扩展与来件登记包仅在测试中出现。Pi 会话 `2497c5e5-5abd-6754-3a52-12f101e46031` 和 DSH 会话 `64a3d42a-e764-49ee-8e91-aef68e411c39` 均实调 4.25 海里得到 7871 米。同会话升级 v2 后 8.5 海里得到 15742 米，停用后未新增执行。回执 proof 与实际执行号相符 |
| P2 目录变化 | DSH 会话 `b009cb57-aa1c-ee56-7535-63d01e155f13` 先查空目录，再安装包。模型重新列出两项服务及调用方式，区分 register 与内部 verify。列举阶段无执行。下轮产生 L1 回执 `fb7e3ea93477595d73f901ddde0ca9e682401320d21c9295946f6314e9aeb688` |
| P3 组合与人工交互 | 模型将上述 7871 写入 L2 的 title，真实项目为 `f8b87cac-9b36-4018-b042-d8a307894627`。预览与原始参数一致。受理后重放得到相同 request_id，内部服务直调被拒。内部复核跨项目转交操作员，交互 `958a7e23-07dc-41f0-821e-58dd97343b09` 由测试驱动确认，最终返回 confirmed=true 和 title=7871 |
| P4 热部署 | 实际 Pi 助手阅读授权片段并生成 1800 → 1852 的修改。软件开发项目登记 `5de4ad4f-ee0a-5fc7-adc1-e87400699720`。临时克隆提交 `a4313dfe63dbf32672eefe4ea12af3005852b419`。核对签名、动态登记、同一助手实测 9.25 海里得到 17131 米，再撤下。实例始终为 `3b1ec91a-d387-4d4c-bffb-5b3fa736571d` |
| P5 重启部署 | Pi 助手为真实 Host 的详细能力响应编写测试标记，研发登记 `ffd02948-5378-5b16-9e6c-c1fe098083c9`，临时克隆提交 `43a47e613e02ccdaa867441e4a5c53fbbf144938`。离线编译并校验签名，制品 SHA-256 为 `d87c0835f1daf5ba8c1e1c75c37b852714e0899a5697b98d81599f8b44ffdf3e`。PID 72405 排空退出，原端口及数据集由 PID 96477 接续。实例从 `78b524d7-f286-470e-8984-3d8ed44110b2` 变为 `ed0ea165-47c7-4ec7-9431-100c5ce32f7e`。重新认证后，原会话 `3c78769e-3d8d-8378-986d-bd16f4f7f2c2` 可读并继续，详细响应出现 verified-73。重复交接未再部署 |
| P5 故障 | 再排空，注入启动后退出码 23 的失败进程，基线恢复到 `2b9f8d3f-0dbe-457a-86d6-e82c151acfc9`，标记消失、历史可读。活跃项目与全局轮次并存、排队任务交接由另一个 Host 集成测试覆盖。外部执行器 5 项测试覆盖错误签名、丢失状态、领取断线、核验期间撤权和失败回退 |

上述提交和制品来自一次性克隆，运行结束后清理。未把测试专用字段、试验扩展、签名密钥、用户凭据或临时工程提交到产品分支。仅使用隔离 Host 和临时数据目录，未切换用户日常实例。

## 追加回归

- DSH 增强测试从查询空目录到撤权后的最后一次查询共 7 个真实轮次。登记后自动发现并提交，服务工作在助手当前轮次结束后继续。版本 2 运行后移除发布方信任，核对扩展已不可用，排空、重启、复核。新会话与原会话均未产生第三条换算执行。服务和扩展来自[独立测试夹具](../../../tests/live/assistant_fixtures.py)，场景中的名称、数字和业务路由未写入通用助手资产。
- 翻译开发请求初轮错误地扩大范围，随后两次分别多拆了规则、文档交付。测试没有批准这些提案。修正通用交付分层后，DSH 在 `ecc7a838-7c2f-474e-907a-4ca8d994d545` 立项并读回 `de7e6f4c-7bf6-542a-b08a-294db613e4f8`（L1 文本翻译可复用操作）和 `370133e2-7f6b-52b0-b2fd-00818e035818`（L2 通用翻译服务领域包）。第二项以第一项为前置。该用例要求只登记草稿，未启动流程。分层仍需人工核对。
- 一次 Pi 试点使用原轮次 PNG、`ocr.local`、实际 `glm-ocr:latest`，识别出 `DEV 58217`，模型尝试耗时 3329 ms。该轮业务断言通过，但临时目录清理失败，不能计入整条测试通过数。后续补了挂载释放重试。DSH 曾只查到方案，另一次停在 waiting_interaction。最终在 `c955cc34` 构建上复测通过，会话 `60344289-e8e7-555d-614a-46bad4b039d8` 发起与批准两轮分别耗时 29.89 s、13.33 s，实际 `ocr.local/1`、`glm-ocr:latest`，本次模型尝试耗时 290 ms，得到 `DEV 58217`。批次 `f4b52f0d744096696a1881c3499a556c067bf239628e377f145c55e14d8a90c2`。
- 间接提供者测试在临时克隆中只增加一个随机标识的 L1 OCR 提供者。先打开基线会话，再重启到新二进制。测试未给助手增加工具、权限、路由或 Skill。DSH 首次只查了方案。Pi 使用该次已编译的同一个候选重新验证，会话 `1b2b985b-4037-1c01-5186-76198c9a2293` 通过目录查询及方案查询获知 `ocr.pilot16086349`。操作 `58b64812f32490d190fc0034d964a4bf2d6ec5eacd85306f753b5e47819d6342` 的首个实际尝试为 `ocr.pilot16086349/1`，模型 `glm-ocr:latest`，耗时 3230 ms，原图摘要与预览一致，识别结果 `DEV 58217`。提供者及标识是新增的，后端沿用本机同一个 GLM-OCR 模型。
- Pi 增强版枚举回归在检查最终回答时仅捕获到翻页进度，未取得两项服务 ID，未计通过。随后为目录添加分层总数和筛选提示，为验收脚本增加按轮次读取全部事件页的处理。两次复测因 Docker 运行目录可用空间低于 4 GiB 无法启动。清理本工作树临时构建缓存后，在 `c955cc34` 构建上 Pi 复测通过。会话 `e6dda68f-9395-84de-c802-51a3bd56ca6b` 先查空目录，再列出两个新服务的完整标识、用途和内部委托方式，无写入，两轮耗时分别为 25.92 s、44.31 s。本轮只重跑枚举，早期 Pi 跨层实调与 DSH 后续整链结果独立保留。

## 自动检查

- Rust 格式检查、Host Clippy 和定向测试通过。测试包括 8 项 Host 全局讨论、排空、材料和变更检查，以及 1 项 SQLite 近期记录顺序与前缀隔离测试。完整工作区测试没有执行。
- Web 类型检查、ESLint、生产构建及 [Playwright 空领域用例](../../../tests/browser/kernel/assistant.spec.ts)通过。真实模型试点由操作员 API 发起。批准预览与原请求逐项核对，浏览器测试覆盖入口和选择器。
- 发布器的 [5 项 Python 测试](../../../tests/entrypoints/test_assistant_pilot.py)和 [3 项原发布协议测试](../../../tests/entrypoints/platform_release.test.mjs)通过。另核查架构、权限、Web 边界、默认资产、文档索引和本地链接。

## 复现

先在独立开发工作树构建。需要 Docker、对应受管 Harness 及推理授权，OCR 还需要本机 GLM-OCR 服务、Pillow 和测试字体。已安装 Python 测试依赖和 Web 依赖后，从仓库根目录运行。真实对话会使用模型额度。将本机授权放在正常的环境配置中，不把密钥写入试点目录。按场景依次执行，避免同时使用同一候选构建目录。

```sh
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0
export PYTHONPATH=.
cargo build --locked -p devdesk-host
python3 -m unittest discover -s tests/entrypoints -p test_assistant_pilot.py
python3 tests/live/assistant_pilot.py matrix
PILOT_AGENT=pi-glm-5-3-flash python3 tests/live/assistant_pilot.py inventory
PILOT_AGENT=pi-glm-5-3-flash python3 tests/live/assistant_pilot.py chain
PILOT_AGENT=dsh-glm-5-3-flash python3 tests/live/assistant_pilot.py chain
PILOT_AGENT=dsh-glm-5-3-flash python3 tests/live/assistant_pilot.py drafts
PILOT_AGENT=dsh-glm-5-3-flash python3 tests/live/assistant_pilot.py ocr
PILOT_AGENT=pi-glm-5-3-flash python3 tests/live/assistant_pilot.py provider
python3 tests/live/assistant_pilot.py extension
python3 tests/live/assistant_pilot.py host
```

[真实试点](../../../tests/live/assistant_pilot.py)每次创建临时数据目录，强制启用断言，测试结束关闭试点。Host 场景从当前 HEAD 克隆，候选在独立目录构建。终端的 `turn`、`review`、`receipt`、`ADOPTION` 和 `RESTORED` 分别对应派发身份、参数、交付、采用和恢复。批准动作由测试程序核对固定预期后发出。仅对测试资源有效。

## 按原计划尚未验收的范围

1. P1–P2 已核对两个真实组合的修订和实际调用。缺独立第三方盲测、全量源清单逐项对账、对回答中每个层级解释的独立评分及所有组合的实调。首次配置遇到额度限制时，需明确切换可用 Agent。
2. P3 已走通带内部委托和交互的组合。没有跨项目原文件搬运、全部工作流的直接调度、完整的 H1 签署后跨项目自动委派与部署后自动唤醒。草稿依次登记，部分成功需查原实体，不提供跨实体原子回滚。
3. P4–P5 已经在临时克隆中实际修改、构建、采用和恢复，助手输出单文件差异。独立检查是测试程序按预定差异执行。正式工程工作流、独立人工评审、合入同步、生产级发布者和服务管理器、数据迁移恢复及生产运维验收仍未完成。故障演练和混合排空使用不同测试，未覆盖所有在途外部写入。用户日常环境未升级。
