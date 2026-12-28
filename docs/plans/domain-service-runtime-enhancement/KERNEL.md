# E1 共享执行内核与部署准入

本轮采用本机隔离目录、独立进程、临时 PostgreSQL 和 MinIO。两种运行形态共用服务契约和纯裁定逻辑，数据库锁、出站适配、文件封存及身份校验在各自的端口执行。以下是功能初验，未对独立物理机、真实财务或生产容量作结论。

## 契约与部署

| 计划 | 实际执行路径 | 拒绝或恢复条件 |
|---|---|---|
| E1.1 | [capability.rs](../../../crates/core/src/service_runtime/capability.rs) 从公开服务生成按依赖路径索引的 v1 清单，记录 Handler、交互动作、会签、模型和工具等允许集合、操作类型、读写目标、固定岗位及 Spec、事务与依赖摘要。 | 显式声明位于 `resources.execution_v1`。缺失私有声明、循环、超过 8 层、非受控宿主操作、动态岗位或未声明动作均拒绝。错误含服务、版本、操作、路径和原因。跨包计算另需 `external_services`、依赖声明与部署授权的版本匹配。 |
| E1.2 | [SDK](../../../sdk/domain/cli/devdesk-domain.mjs) 调用同一 Host 校验器。开发安装、受理、执行，固定包启动，分发预备、切流、受理、接管和派发前复核。 | `capability_snapshot` 需要版本 1、来源、毫秒过期时间和逐项 grants。拒绝清单只收窄。开发配置由 `DEVDESK_EXECUTION_PROFILE` 指定，可按 services 分服务。未升级的存量发布沿用历史契约，部署设 `require_execution_v1=true` 可禁用该兼容入口。 |
| E1.3 | [reduce](../../../crates/core/src/service_runtime/continuation.rs)、岗位与技能装配、Spec、采纳、会签人去重和取消由 Core 处理。开发端保留项目引擎，严格模式可消费部署方提供的固定模型回执。集群端对同包私有调用逐层验证、转交问题和采纳。 | 私有服务只可使用获准的内部操作。会签沿用签名人数，不能由 Handler 下调。工具限定输入或获批的原子写。开发端冻结回执需匹配制品、角色、操作、主体、模型、技能和输入，只允许唯一结果。 |
| E1.4 | [provider.rs](../../../crates/core/src/service_runtime/provider.rs) 为 OCR 和 Agent 选候选。两者均按契约、区域、部署方式、版本锁、质量证据、成本和实时容量过滤，再依策略排序。 | 连接及密钥留在部署侧。Agent 轮次发放前登记金额和名额，交付、检查点或核对后留下独立计费证据。失联或过期不自动换模型重送。计费样例为部署方预估单价，真实供应商账单仍由对应渠道核对。 |
| E1.5 | [签名包验收](../../../tests/entrypoints/runtime_execution.py) 在开发、集群比较同一份 ZIP 的逐步里程碑和结果。两个内置包另走开发态四模式。 | 过期、缺授权、错签名、摘要不符、轮换及撤销、嵌套缺授权、未声明动作和多签重复投票均有拒绝断言。 |
| E1.6 | [decision.rs](../../../crates/core/src/service_runtime/decision.rs) 从冻结状态、执行范围、读集、意图、时钟和事实生成继续、等待、暂缓、核对、停止、补偿或结案的裁定，给出事件、原因、必需事实、唤醒和重试增量。 | 存储冲突不消耗业务预算。容量暂缓有上限。未知回执进入核对，业务拒绝及交付不合格各有独立原因，已启动写入仍受结清门禁约束。 |
| E1.7 | 两端在外部工作前提交意图，锁外调用，锁内重核请求、步号、修订、世代、实例、租约、授权、取消及读集。结果先以命令身份独立存放，成功提交步骤才推进游标。 | 旧执行权返回的事实仅供核对。原步骤提交失败重用已核定记录。开发端项目写仍使用项目命令回执，不能用服务端模拟成功替代。 |
| E1.8 | v1 continuation 固定解释器 `devdesk.service/1`、步骤、包、依赖、契约、读集、时钟、生成标识、状态和观察摘要。具体模型、工具及文件结果在原事件、轮次和回执中。 | 检查点校验摘要用于检测损坏，来源可信性仍依赖受保护的账本和归档。离线重算只读取原步骤的行快照。缺少必需事实、解释器或依赖变化均拒绝。旧版未生成 continuation 的非严格单可继续处理。 |
| E1.9 | [admission.rs](../../../crates/host/src/cluster/admission.rs) 为固定和受管制品校验签名或部署方授权摘要。签名部署按 trusted_keys 验证。未签名固定部署用受保护配置中的 packages 摘要清单，`strict_trust=true` 要求显式 authorized_digests。 | 可用 0600 的 withdrawals_file 实时撤销摘要、密钥或授权。轮换采用预置新旧公钥后撤销旧钥。已初始化部署可设置 `recovery_only=true`，无需加载 ZIP 即可启动 Control 和逆向 Adapter，禁用 Runtime、切流、后台分派及新受理。仍需原身份、权限和独立审批，保留查询、终止、核对与补偿。 |

### 恢复和迁移的校验边界

新写入的 `continuation.frozen` 覆盖输入、文件引用、服务和版本、组织、父子关系和交互模式。审批答复和模型交付等新事实允许在暂停后到达，禁止借此替换冻结输入。恢复还校验原调用的主体、项目、范围和发布版本。租约所有者与世代允许合法变化。

显式协议迁移只允许在安静的交互等待点进行。发布端先核对审批、请求与发布修订、源和目标包、绑定和回退能力。内核 `repin` 验证原检查点，保留实际执行时的操作印记，并记录目标权限摘要、审批指纹和前一个封印。变更随迁移事件同事务提交。普通接管不能改写版本。

### 可复验入口

```sh
export DEVDESK_SDK="$PWD/sdk/domain"
node sdk/domain/cli/devdesk-domain.mjs preflight service.zip --host target/debug/devdesk-host --target profile.json --inventory
node sdk/domain/cli/devdesk-domain.mjs preflight service.zip --host target/debug/devdesk-host --target profile.json
target/debug/devdesk-host --role preflight --replay checkpoint.json
python3 -B tests/entrypoints/runtime_execution.py --out target/e1
DEVDESK_TEST_E1=1 python3 -B tests/entrypoints/domain_runtime.py --topology machines --suite G --out target/e1-g2
python3 -B tests/entrypoints/domain_runtime.py --topology machines --suite R --out target/e1-r
python3 -B tests/entrypoints/domain_runtime.py --topology machines --suite U --out target/e1-u
```

`--inventory` 只提取声明，输出 checked 为 false。正式预检必须去掉该开关。签名 ZIP 和可运行目标配置样例由 runtime_execution.py 生成，测试使用临时签名者。离线回放文件取归档事件的 checkpoint 字段，使用对应步骤提交时的事实。该命令复核原步骤裁定，不调用 Handler、模型或业务目标。U 需要不同的旧二进制，可用 DEVDESK_BASE_HOST 指定。

## 本轮初验记录

- 签名 ZIP 摘要 `afb14cb00e376279c9e0b53ac68eb03bfd2ceeca5060e26edfd1a58cd66fcdd7`。开发与集群的确认、取消、禁止交互、文件摘要及固定模型交付结果一致。三层服务 `9217a594-eaba-4108-8689-28ddf7354fa7` 更换 Control 后转交和两级采纳完成，末步离线回放返回 close，替换解释器被拒。轮换、热撤销、无包查单和停止通过。原始记录在 `target/e1/{execution,parity}.json`。
- G 的真实 Pi 和 GLM 5.3 Flash 调用 `751d3602-7515-49d7-81c8-c5bfe49bde83` 跨进程完成两轮。选择记录依次显示地域不符、版本不符、无可用容量和选中。每轮独立记录一次费用。工具提权被拒，原子回滚、显式核对、取消和过期通过，另一路交付得到 spec_mismatch。见 `target/e1-g2/agent.json`。
- 本地两个内置包的定向 `builtin_packages_run_in_every_driver_mode` 通过，分别为 software-development.workflow-feature-development 和 domain-onboarding.onboarding，每个均验证四种驱动能实际发起步骤。报告见 `target/e1-*/driver-modes.json`。本项采用脚本驱动器，真实模型链路另由 G 覆盖。
- R 与 U 通过，含签名准入、灰度、在途交接、回退、旧控制面丢失回执后核对退款、旧请求在新节点恢复、丢失迁移回执后以同一审批重取、单独批准回退。证据为 `target/e1-r/release-status.json` 和 `target/e1-u/rolling.json`。U 的独立账本样例仅验证跨版本兼容性。
- 普通服务的无包退款另用 [Saga 矩阵](../../../tests/entrypoints/runtime_saga_matrix.py) 的 partial_unsealed。支付后关闭原进程，空 packages 和 recovery_only 重启，拒绝新正向审批。中途停止补偿者后核对原流水，退款 4000、2000、4000，库存已全部释放。
- 定向单测通过 Core `service_runtime::` 11 项、Host `services::runner::`、`services::composition_tests::` 和 `ocr_policy::selection::` 合计 48 项。初次宿主回归发现旧待办没有 step 时无法续期，现仅在实际执行步骤前强制有效步号，重跑 48 项全部通过。见 `target/e1-core-verify.log`、`target/e1-local2.log`。SDK CLI 的 Node 语法检查及三个验收脚本的 Ruff 检查通过。
