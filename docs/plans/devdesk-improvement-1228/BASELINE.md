# 评审依据与观点复核

[总计划](PLAN.md) · [49 条发现](FINDINGS.md)

2026-12-28，main `c6e8f450d0e15e7a21cc6bffa5972dac5f48363b`，DevDesk 0.6.0。来源为 Gemini 七个主题分册、GPT 的代码复核与局部探针，以及维护者对结论的取舍。原始评审在本地忽略目录 `review/`，本文与发现明细可独立阅读。此前定向测试共通过 331 项，另有工具定义与 NodeNext 检查失败。以下测试为**此前评审记录**，四轮整改均未开始。

## 设计意图与架构判断

面向的核心用户有两组。一组需要把行业规则、例外和签字权整理成可实施的服务，一组要经营这个服务，为每一笔请求负责。软件开发和领域接入是第一组用户的工具，也是检验平台抽象的重型用例。最终客户消费的是产出的 L2 服务与可选 L3 页面。

- **业务层次**。L0 管身份、状态流转、授权、记录与恢复，L1 提供可替换的工程或材料能力，L2 定义规则和交付，L3 提交、观察、答复与取件。包可带前端，处理器执行不依赖页面常开。边界依据见 [设计分层](../../design/layers.md)。
- **代码依赖**。domain 与 spi 定义类型和能力契约，core 做判定，adapters 实现存储和执行，engineering 与 engineering-adapters 承接工程能力，host 装配。编译期依赖、运行时回调、产品 L0–L3 不能一一对应。七个 crate 并不要求七个独立服务。
- **开发链**。配置源通过修订引用进入 Standard、项目保存配置与实例冻结输入。业务主管提出计划，工作流依照依赖、授权、交付和复核推进。接入包从 preflight 到 receive、launch、link，正式研发通过带修订的委托交给软件团队，交付观察器等待签收。应用到真实工作时必须追到候选、测试树、审阅回执和首单接收，不能由一段总结替代。
- **生产链**。签名包经过预检与发布。Control 受理并冻结版本，Runtime 在数据库授权期内推进处理器，外部效果经专门执行端形成回执。PostgreSQL 管写权威、身份和检查点，对象存储管文件与归档，Agent 执行端与业务 Adapter 各有授权。回调、SSE、feed 是不同观察路径。
- **关键取舍**。工作流管理多人、多步、可返工的工程活动。服务请求管理外部承诺和可恢复的业务进度。保留两者有理由。最值得统一的是等待原因、可用动作、已生效进度、身份与错误含义。把项目工作流强行搬进生产或把两个状态机合成一个，都不能直接修正本轮复现的问题。

## 值得保留的设计

平台区分 Agent 提议、宿主提交、外部目标履行和用户签收，冻结输入与写入前的执行权复核为恢复提供依据。已有模型序列测试、同包对照、失败注入与分层检查，适合继续扩展。

## Gemini 观点的复核

下文旧编号指 Gemini 的定位 P、架构 A、存储 D、Agent G、安全与租户 S、工程 E、前端 W 分册。无前导零的 D1 等属于旧编号，C01、R01、D01 等对应本计划发现明细。架构约束 A1–A3 的定义另见仓库指南。

### 影响排序的五处判断

1. **A3 的重复 Delivery 推论不成立。** `crates/domain/src/workflow/obligations.rs:120–125` 的确有“共享同一交付类型就不强制”的注释。但函数只检查映射包含关系。上游 `crates/core/src/workflow/planning/auto_planning.rs:198–225` 给共享类型生成 shared_step_id，仍登记到 base_step_deliveries。下游 `crates/domain/src/workflow/auto_plan.rs:633–681` 同时匹配步骤键和类型，调用 obligations::resolve，并按复合键取 profile。1325 行起有共享评审交付仍继承人工确认的测试。**应改的是过时注释与缺映射的诊断。** 无 result 输出、历史合同缺映射仍需单独论证，没有据此认定所有义务都是可强制的。
2. **G7 的固定 Codex 判断已过时。** 第四轮验收报告第 67 行确实记录过当时 3 次诊断失败。当前 `crates/core/src/workflow/improvement/triage.rs:159–226,244–315` 支持显式只读诊断 Agent、项目授权范围内的旧组合、默认跟随主管实际 Harness 和模型。无等价组合时要求配置。测试 `crates/adapters/tests/support/finding_triage.rs:792–878` 包括 Pi 与 GLM 及独立选择后恢复跟随。不能用旧故障证明本版写死 Codex。是否登录和真实驱动能否运行另行验收。
3. **S1 混合了三种不同约束。** 配置预览绑定、对象修订校验、提交事务的并发控制是三件事，见 D07。直接安装、受管发布、生产准入各有不同条件。生产 `cluster/release.rs:46–57` 核验可信包，`scripts/release/domains.py:76–89` 在构建验证中检查文件集合与摘要。不能从直接安装路径反推生产没有签名与完整性控制。
4. **S3 关于隔离与用量的结论过宽。** RLS 已有实现，部署前提和覆盖面有边界。用量读异常会走 unknown 默认计数，缺少准确归因。详情见 D04–D05。
5. **E2 关于没有性质验证的结论过宽。** `crates/core/src/service_transactions/model_tests.rs:67–97,470–555` 包含模型驱动的操作序列、异常和余额对照。基线评审已运行该组。可继续增加系统化生成和失败缩减，但不能用是否依赖特定测试库来判断有没有这类覆盖。

### 其余主张的处理

| 旧编号 | 判断 | 对当前基线的解释 |
|---|---|---|
| P1、P2 | 保留问题，改变归因 | 一体交付与内置工具包留在开发端符合定位。真正需要澄清的是产物的目标兼容级别及跨环境证据。D01、R01 |
| P3、P4 | 部分成立 | 已有大量夹具和局部演练，外部行业、独立环境与生产容量仍有空白。D02、D18、R12 |
| P5、P6、E7 | 部分成立 | 概念和目录很多，设计文档也明确标出不少目标态。最容易误导的是短指引遗漏关键条件，例如幂等窗口。R03 |
| A1、A5 | 部分成立 | 工作流与服务请求的粒度和持久化要求不同。通用内核可以复用判定，项目存储端口无需强制给集群复用。见设计意图、R01、R07 |
| A2 | 事实大体成立 | workflow 在生产是岗位轮次，允许检查点、工具、再次交接。旧文称单轮推理过窄。四项差异中两项没有可执行对照。R01、R02 |
| A3、A4 | 部分成立 | 宽口径命中与全局注册存在。命中数不等于缺陷数，全局枚举不证明项目有权调用所有扩展。D10 |
| A6、A7、A8 | 不作故障定性 | 进程级池、单二进制、同步驱动本身合理。需定位锁持有、实际并发、阻塞池与暴露入口。R07、R09、R10、R13。Host 还有无默认工程功能的构建测试 |
| D1、S2 | 事实成立，范围缩窄 | 源存储允许覆盖。同版不同包是按摘要区分的有意设计，`crates/adapters/src/domain_packages/tests.rs:12` 有迁移测试。风险在只用版本定位内容。D08、D09 |
| D2、D3、D5 | 部分成立 | curl、共享写入、独占回退有具体证据。没有实测所有出站都用临时文件，也未证明已有死锁或跨库损坏。R07、R09、R13 |
| D4 | 历史指标保留 | 目录重建与大状态开销值得关注。现行实现已有快照与索引路径，不能用某个循环替代当前整体复杂度测量。D18 |
| D6、D7 | 范围有限 | 试点布局运维限制明确。现有常规布局有备份与部分迁移。交付包和迁移存量业务数据分属不同操作。R08、D02 |
| G1、G3 | 成本成立 | Harness 维护矩阵、文档进程暂存有成本。约 90 MiB 是构建脚本中的估计，基线评审未测实际磁盘峰值。D19 |
| G2、G4 | 部分成立 | 常驻模块保留状态已局部复现，不能推断内置包已串用资料。启动可能耗尽预算，但执行器有剩余时间判断。R05、R11 |
| G5、G6、G7 | 有证据也有推测 | 补交确有历史样本，不能以单次样本评估所有模型和行业。RSI 的可发布性与数据结构值得改进。D11、D12、D22 |
| S4 | 成立 | 开发 Webhook 登记和撤销的密钥保留可定位。D21。新发现的在途回执竞争见 R04 |
| S5、S6 | 须决策 | 本地操作员、由令牌代表的主体、独立签署人、受托主管有不同证明能力。静默决定须预授权，不能视为任意 Agent 自动取得签字权。D03、C10 |
| S7、W1、W2 | 部分成立 | 同页信任和版本组合是实际成本，限流本身合理。第 5 个流没有明确拒绝反馈才是具体问题。D15、C13 |
| E1、E4 | 保留维护风险 | 文件体量可复算。大量 Rust 文件混排测试、正式代码与不变量断言。未按可达性逐个证明的 unwrap 数量不作为故障率或风险优先级 |
| E3 | 一项复现，一项未证实 | 工具修订检查失败已重跑。时钟偏斜偶发失败仅见 REMAINING.md 记录，未重跑，不能认定当前存在租约错误。D17 |
| E5、E6 | 部分成立 | SDK 声明、运行时、打包脚本确有不同步。各语言存在原因，先修消费者测试和入口发现。C02、C09、D14、D17 |
| W3 | 部分成立 | 是填充时估算和共享时钟轮询，不能按所有命中与每个页面分别计费。D16 |
| W4 | 已独立复现特例 | 控制组普通正则通过，含双引号的特例失败。D13 |
| W5、W6、W7 | 部分成立 | 固定骨架和多套校验有边界。已有共享判例和真实 Host 工具链，不把过去的每项错误追认成本版缺陷。D14 |

## 评审时的定向检查

在仓库根目录执行，Node 24.13.0，TypeScript 5.9.3，Cargo 1.99.1。未运行全工作区、浏览器端到端、真实模型与目标、跨机故障、正式容量或归档恢复验收。后续以对应计划重新取证。


| 命令或检查 | 结果 |
|---|---|
| `./scripts/check/check-architecture.sh` | 通过。严格工程词汇 0，深层历史计数 2 文件 3 处，宽口径 48 文件 168 处 |
| `node scripts/check/check-web-boundaries.mjs` | 通过。五组检查均 0 |
| `python3 scripts/check/check-docs.py` | 通过。152 份当前文档、crate 清单及本地链接 |
| `node sdk/service-client/generate-types.mjs --check` | 通过。对照 C02、C03、C09，不检验真实响应或 NodeNext 消费项目 |
| `python3 scripts/check/check-tool-definitions.py` | **退出 1**。revision_literals 11 > baseline 10。示例见 crates/core/src/session/conversation/rules.rs:926、crates/host/src/assistant/catalog.rs:75、domains/release/candidates.rs:71。未更新基线 |
| TypeScript 消费者 | **NodeNext 退出 2，4 个 TS2834**。ESNext + bundler 对照退出 0 |

### Rust 共 262 项通过

```sh
cargo test --locked --offline -p devdesk-domain --lib
cargo test --locked --offline -p devdesk-core --lib service_runtime::
cargo test --locked --offline -p devdesk-core --lib service_transactions::
cargo test --locked --offline -p devdesk-host --bin devdesk-host services::feed::
cargo test --locked --offline -p devdesk-host --bin devdesk-host -- services::webhook_tests:: services::approval:: services::accounting::
cargo test --locked --offline -p devdesk-adapters --features test-fixtures --test orchestration -- diagnosis_follows_saved_runtime_and_waits_before_creating_any_work independent_diagnosis_agent_is_frozen_and_can_return_to_following
```

依次为 106、91、47、3、13、2 项，均 0 失败。最后一组首次按单 crate 运行未加 test-fixtures，因 open_fixture 等未启用报 E0425/E0599。核对 crates/adapters/Cargo.toml 和 sqlite_store.rs:106–107 后按上方命令运行通过。这个失败属于单独运行该目标时的编译前提。诊断测试使用夹具，未调用在线模型。

### Node 共 69 项通过

```sh
node --test tests/entrypoints/service_client.mjs
node --test plugins/domain-onboarding/services/*/tests/*.test.mjs
node --test tests/entrypoints/service_transactions.mjs sdk/domain/tests/{bundle,rules-parity,service-digests,material-receipts,state-bindings}.test.mjs
```

依次为 10、13、46 项。最后一条使用 zsh / bash 的花括号展开。客户端常规测试有假 Host，未启动生产集群。331 是现有测试的通过数，未把下方反例、静态检查、未执行或被过滤的测试加进去。

### TypeScript 复现

```sh
web/node_modules/.bin/tsc --noEmit --module nodenext --moduleResolution nodenext --target ES2022 --skipLibCheck false sdk/service-client/index.d.ts sdk/service-client/transactions.d.ts
```

另在临时目录将 node_modules/@devdesk/service-client 链接到当前源码包，consumer.mts 导入下列两个入口。分别使用 NodeNext / NodeNext 和 ESNext / bundler 作为 module / moduleResolution，其余参数同上，编译 consumer.mts。前者 index.d.ts 第 6–7 行、transactions.d.ts 第 4–5 行报相对路径缺扩展名，后者通过。未重新发布归档。

```ts
import { createServiceClient } from "@devdesk/service-client";
import { createTransactionClient } from "@devdesk/service-client/transactions";
void [createTransactionClient, createServiceClient];
```

## 四个独立探针

全部运行过。用例以打印实际观测为主，退出 0 表示探针执行完，不表示产品没有问题。未来修复后应根据理想行为断言。

| 文件与执行方式 | 评审时观测 | 边界 |
|---|---|---|
| client-probes.mjs 用 node 运行 | feed 恢复 [1,3]，坏帧后 [1,3]，空流 attempts=2 打开 6 次，400 有 4 次块请求，503 有 16 次，重试完成 signal 留 3 个监听器。三个等待状态未声明，compacted_through 未声明且不允许附加字段 | 真 SDK，注入 fetch，构造响应，枚举与 Schema 直接比对 |
| pages-probe.mjs 用 node 运行 | 请求目标 150、实际 125，审批目标 220、实际 200，重复后不动 | 直接从 TS 文件提取 pages，复用调用点参数与按钮递推逻辑。Node 可能提示类型剥离 API 为实验特性。未跑浏览器 |
| lifecycle-probes.py 用 python3 运行 | sending → dead → pending，独立进程计数 [1,1]，常驻 [1,2] | 原 SQL 在内存库执行，模拟先后顺序。真实 Node bootstrap 配临时计数器，无 Docker，无真实通知投递 |
| bundle-probe.mjs 用 node 运行 | 两段均能由 Node 导入执行。SDK 一段通过，一段报字符串没有结束 | 真实 SDK 与测试帮助函数，临时最小服务 |

探针文件名用于追溯原评审。正式验收应将上述输入与预期变成仓库内可独立运行的断言，不能依赖本地评审目录。
