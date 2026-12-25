# DevDesk 助手正式交付记录

## 目标和边界

本次只处理 `xfork24/devdesk` 的 [独立验收分支](https://github.com/xfork24/devdesk/tree/acceptance/devdesk-assistant-20261225) 和主工作区数据目录的 4392。主工作区的源码、`main`、另一台 4393 和业务项目不作为改动目标。签名发布者、审批窗口、数据集、原实例、回退依据由操作员在进程外保存。研发 Agent 仅获得需求和平台允许的能力。没有向模型提供发布私钥、凭据或自由启动命令。

## 运行方式

- [Host 交付入口](../../../crates/host/src/assistant/delivery.rs) 读取 `DEVDESK_ASSISTANT_DELIVERY` 指向的私有队列。当前授权对应项目必须启用，包摘要、该包自己的 epoch、工程目标、保存的配置修订以及配置内容都要相符。`query.domain.active` 顶层 epoch 是全局时钟。此次实际为 20，软件开发包在 `domains[]` 中是 19。误用 20 时，目录降级为只读，未领用、未创建任务。修正后在原会话重新发现并进入待审批。
- 用户在「工作与待办 → DevDesk 助手」对绑定的原操作号单独批准。Host 先记不可重复领取的意图，使用平台的 `domain.entity.put` 和 `domain.workflow.start` 登记工作并启动保存的入口。任务、需求、评审、设计、实现、回归、PR、签署与合入由软件开发包负责。`capability.result` 查询原执行和部署回执。只有意图时按原实体和执行记录查证，不能重发需求。
- [外部控制器](../../../scripts/release/assistant_delivery.py) 在可信的运维检出运行。仅在 macOS 验证。CLI 顺序为 `操作 私有目录 操作号`。首次登记用 `enroll DIR bootstrap --spec FILE --publisher KEY`。规范文件包含 port、data、cwd、launcher、packages、web、operator、expires（毫秒）、project、configuration、repository、branch、bootstrap（完整 SHA）、title、type_ref、digest、acceptance（path 和 expected）以及需要提前确认的 credential_checks（默认 github）。KEY 位于目录外，初次可生成，权限为 0600。不要提交本机文件。
- 首装使用 `stage DIR bootstrap --checkout CLEAN --binary SIGNED --publisher KEY`，要求操作员已核对构建来源。正式交付使用 `observe DIR OP`，再由独立发布者执行 `build DIR OP --source REVIEWED_SHA --publisher KEY`。核对请求、原轮次批准、根工作流完成、PR 合入和同步、GitHub 的仓库、目标、候选和合入版本。干净检出离线构建，须预备 Cargo 和 npm 缓存。独立试启动、校验制品并冻结新旧版本，另行核准整个计划摘要后使用 `apply DIR OP --approval SHA256`。不能把模型输出当作批准。
- 切换前核对签名、文件树、PID、端口、数据锁和在途工作。排空按实例 ID 绑定。退出后使用 APFS 写时复制冷备，使用该数据目录的固定签名路径和启动器锁。恢复只更换程序和 Web 文件，不自动回写数据。仅适用于已核实前后兼容的同格式数据。升级后复查认证、新进程身份、原项目和包、Web 首页、助手目录、原操作和独立用例。
- 重复 `apply` 不再次切换。`inspect` 只查状态。`reconcile DIR OP --approval SHA256` 可在执行器断线后重新核对在服版本。没有在服进程时查启动器和备份，确认回退条件后使用 `restore DIR OP --approval SHA256`。拒绝未知监听者、变更的基线和不匹配的授权。外部日志、备份和密钥只在本机保存，明文日志不得发布。

## 4392 实测

| 检查 | 证据 |
|---|---|
| 构建 | 合入当时的 `origin/main` 后以 `d63f9245f4d9193c62b78d1cd4e9915b76ca0889` 为首装。架构、默认值、Web、两个 Host 组合的 Clippy 和 8 项针对性 Host 测试通过。独立克隆 release 编译通过，npm 离线缺缓存后按 lock 安装并构建成功 |
| 上线失败与真实恢复 | 旧实例 `d0e2b3f4` 排空退出。签名 Release 在启动时等待本机钥匙串授权，未监听。超时前通过启动器终止候选。外部执行器恢复旧制品 SHA-256 前缀 `46f40d27`，复验实例 `f2ee47cb`、端口、认证、原项目和 Web。后续控制器增加排空前凭据预检及未监听超时处理 |
| 首装 | 同一干净源码按机器原来的开发 profile 构建，保留原凭据方式和包。签名、排空、冷备、启动和复验通过。实例 `fc3577e0-0633-4bf3-b7df-df359b2db7ea`，制品 SHA-256 为 `f641a78edacd1f6f881bed66a4ba26491b7c494da2409ab85595bc478cc01f8b`。此项只证明正式数据集已接通助手，不计为正式工作流产出的 Release |
| 清点 | Pi + GLM 5.3 Flash 会话 `d798a157-80a1-e9f6-ecc7-25e9d8f22d8c`，轮次 `8823925a-329a-b125-9c0b-1a82c7ff5bfb`，128.529 秒。同一快照 `ec0f02d4…43642` 分 22 页共 524 项。L0–L3 分别为 423、82、13、6。468 项只读、23 项限工作流、9 项限内部委托、4 项可提交、13 项材料操作、6 项工作台、1 项正式研发。逐项核对无遗漏、重复或错误路由，回复包含全部 13 个服务 ID 与标题。未执行任何业务。用[回执核对脚本](../../../tests/live/assistant_inventory.py)传入地址、会话、轮次和 `--delivery` 可核对相同版本 |
| DSH + GLM 5.3 Flash | 原会话 `642d00ff-baf0-23d4-2498-16c3b4660ee6`，操作 `86842f1abbfc4707fc34caefff84e6ce1b28974200fa441e7dcd3320c329f85b`。批准轮次 `3c304d98-6f4a-1134-3ed1-51bf1ba4c0db`。项目 `8c482db1-6e8a-454e-8fd6-e9d828dec3fd`，项目配置第 1 版，标准及工作流第 28 版，Rust 驱动。Feature `8d32070f-d77c-5ca0-8ba0-1e9b450514c6`，执行 `60a106df-5b4e-8561-9a40-eefda20e764a`，共 21 步。助手给出 Rust 建议和回归断言，要求只为详细能力响应增加顶层整数 assistant_protocol=1。实际代码责任按工作流回执核对 |

## 正式研发门禁

- 项目在首次推送时登记。原 Feature 冻结起点为 `d4965211`。通过 `repository.refresh` 原生操作 `66c4ee29-f3e2-0025-0afb-96b08628d6ef` 将项目主线刷新到 `d63f9245`，已冻结的工作树保持不变。GitHub 发布策略只为专用目标追加了精确条目，账号 ID 494524，未变更 GitHub 规则。该目标初始无保护和生效规则。内部其他 PR 目标未获得通配授权。
- Pi 分析师交付 PRD `7ebf7ecc-265e-e9e7-ad41-6608337de03a`，OpenCode 独立评审回执 `4a1620f7-5c1f-b000-a84a-486e46630f3c` 判定通过。Codex 在本轮技术验收授权范围内核对输入、输出和分支，通过带修订前置条件的 `workflow.step.confirm` 确认此阶段，理由中记录了代理身份。无业务签署。流程完成需求、评审、源码基线 3 步。
- 原测试执行 `22005ee4-3b47-fbeb-c190-4c6acca0abd3` 导出目录出现额外 Finder 文件。逐一核对 3741 个 Git blob 全部相符，仅将未受控且头部为 Bud1 的 `.DS_Store` 保存在发布目录的 incidents 下。未更改受控文件、job 或平台回执。原 job 的 start_dispatched 为 false。平台只读核对请求 `0d9af800-629c-c448-4ed8-cc6d32ef7276` 仍缺可采信完成回执，返回 human_required。调度 Agent 已介入。设计首次导出也失败，已由调度 Agent 登记重试。禁止把重新检查计为测试成功。
- 原助手会话通过 `capability.result` 回查轮次 `859f1669-1028-718e-8a74-1c7e3d48ced0`，区分 accepted、needs_reconciliation、无合入证据和无发布证据。队列仍为同一份 intent 和 request。工作树随后增加审批中的目标项目、待处理步骤、原因、审批状态和队列交叉核对。
- 工程项目在创建时自动选择了 `cargo test --workspace`。默认 Docker 沙箱未包含 Rust，网络关闭，目录只读，临时目录禁止执行。正常全仓测试还有标为 ignored 的专用用例，当前通用 Cargo 报告器要求每项报告 ignored=0。不能将本机通过的另一条测试伪造成当前受管步骤的回执。
- 受管镜像的单独环境检查中，允许临时执行时 SDK、Worker 和发布测试共 35 项通过。按实际的 noexec 约束，SDK 测试调用临时 build.sh 被拒。用原生项目报告器和只读无网容器执行兼容的 Python 平台回归，74 项通过。以上只验证环境。主机上的独立仓库回归、PR 审查与 CI 均需单独核对。
- 新暂存目录改为隐藏目录，保留旧格式恢复和精确清单验证。新增对双份暂存现场、额外 Finder 文件和原始文件保留的测试。影响分析清单补登记上游引入的 host_tuning.rs。当前工作树 Python 入口套件 142 项通过，导出子集 3 项通过、2 项标为忽略。已验证本机发布器遇到活动轮次即拒绝切换。

## 按 PLAN §7 核对

| 阶段 | 已核对 | 尚未验收 |
|---|---|---|
| P1 | 两种自定义组合、拒绝不兼容组合见[首轮记录](EXECUTION.md)。4392 完整快照逐项核对了 524 个注册项和全部服务名称 | 完整回答语义的独立评分与切换后所有修订重放 |
| P2 | 首轮真实陌生 L1、间接提供者、L2 接入和变更后撤权。正式环境清点了真实服务 | 两组合共同的独立第三方盲测及全部变更顺序 |
| P3 | 首轮实测跨层产物、委托、交互与幂等。本轮同会话恢复和操作号回查 | H1 实际签署后的双任务委派与部署后唤醒 |
| P4 | 正式项目已由助手发起，真实角色已交付和评审需求。试点中有助手生成修改和同实例热更新 | 正式实现、独立代码评审、合入同步及正式热更新复验 |
| P5 | 4392 真正排空、冷备、恢复、首装和接续，同一数据集身份和项目清单一致 | 正式研发产物签发、Release 凭据、正式切换及原用例复验。未验证不兼容数据迁移或多机高可用 |

工作区的控制器是本机操作员运行的 CLI。它没有提供独立系统账号、远程密钥托管、开机自启或常驻监护。运维需从可信、固定版本的运维检出运行，隔离执行帐号和发布私钥。正式发布的前置条件不得从隔离试点推导。
