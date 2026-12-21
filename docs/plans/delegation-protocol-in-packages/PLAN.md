# 委托协议下沉到领域包

状态：2026-12-21 第二版；同日实施 D0、D1（信任级别）、D3（服务类型由包声明）、D2/D4 的协议边界、D5 守卫与 D3b 的自检部分，见 §8。搬进独立 L1 crate 未做。

## 1. 问题

Host 现在把"交付领域包"这一种跨领域委托的业务规则写死在代码里。入口名 `sdk.domain-package.v1/v2` 被识别为"受管入口"后，Host 额外做了一整套只属于"领域接入 ↔ 软件开发"这门业务的事：

| 位置 | 行数 | 写死的业务内容 |
|---|---|---|
| `crates/host/src/domains/handoff.rs` | 775 | 受管入口判定（`managed()`）、H1 合同校验、基线提交核对、标准页生成、受管构建和签名 |
| `handoff/contract.rs` | 282 | 服务类型只能是 `package-delivery` / `package-change` / `package-repair`，修复委托字段 |
| `handoff/acceptance.rs` | 348 | 从 H1 写出验收标准（service 块、用例、页面） |
| `handoff/receipt.rs`、`release/receipt.rs` | 423 | 验收回执签发与采纳、工具链绑定 |
| `handoff/plan.rs`、`repair.rs`、`reuse.rs` | 约 500 | 计划核对、修复基线、跨根复用 |
| `release.rs`、`release/*.rs` | 约 8000 | H2/H3、试装、留验、批次、覆盖核对、影响面、反馈路由、签署撤回 |

问题：

1. **违反分层。** L0 Host 应只做通用的委托验证和转发；"交付物是领域包""要跑哪些验收用例""H1 有哪些字段"是 L2 业务规则。
2. **不可复用。** 新的强保障委托（例如"质量巡检 → 施工整改"也要签合同、出验收回执）只能改 Host。
3. **改动成本高。** 每次调整验收协议都要改 Host、重建、重启，并且影响所有领域。

## 2. 为什么领域 worker 是受限的

限制是平台主动设计的，不是 Docker 自带的。`crates/adapters/src/domain_packages/worker.rs` 对每个领域处理器执行：

```
docker run --network=none --read-only --cap-drop=ALL --security-opt=no-new-privileges
           --memory=128m --cpus=1 --pids-limit=48 …   # 每次调用 15 秒上限
```

生产环境只走这条路径（本机 Node 后端只用于测试），内置包和外部包同样对待。原因有三个，第三个最重要：

1. **隔离第三方代码。** 领域包可以来自外部组织，签名只证明来源，不证明代码无害。没有网络和写权限，恶意或有缺陷的处理器拿不到凭据、改不了其他项目的数据、也不能把客户数据发出去。
2. **资源有界。** 单 Host 同时服务多个领域，处理器不能占满 CPU、内存或进程数。
3. **副作用必须经过 Host 才能恢复。** 处理器被设计成"状态 + 输入 → 下一步状态 + 一个效果"的单步函数，所有对外动作（写文件、调用材料处理、发起交互、调用其他服务、写实体）都以 `effect` 返回，由 Host 按"意图先行"执行：先持久化意图，再执行，再核对回执；进程崩溃或超时后，Host 能判断每个副作用做没做、要不要重试。如果处理器自己 `git push`、自己写磁盘、自己联网，这些动作 Host 看不见，崩溃后既不能安全重试也不能核对，同一个请求可能执行两次。

所以第 3 点对内部包同样成立：即使完全信任内部包，也不应让 worker 自己执行源码导出、构建和签名，而是让它**决定做什么**，由平台扩展**按意图先行执行**。

### 2.1 worker 限制与 Agent 容器权限是两套东西

上面的 `docker run` 参数只用于 **L2 领域处理器 worker**（领域包的业务代码），对所有包固定不变。Agent 所在的容器是另一套，由 `crates/adapters/src/harness/docker.rs` 启动，权限来自步骤上冻结的两项配置：

| 配置 | 作用对象 | 现有预设 |
|---|---|---|
| `harness_permission_ref` | Agent 能用哪些工具、能否改文件、能调用哪些平台操作（`platform.allowed_operations`） | `harness-read-only`（评审、设计）、`harness-full-access`（开发者、主管） |
| `sandbox_permission_ref` | Agent 容器的文件系统（只读 / 可写工作区）和网络 | `sandbox-read-only`、`sandbox-full-access`（两者网络都开启） |

此外，工程测试、外部工具各在独立的执行容器里运行。所以"worker 无网络无写权限"不影响开发者 Agent 改代码和跑测试；它只约束领域包在运行时自己能做什么。


## 3. 信任分级（采纳评审意见）

| 委托双方 | 证据规则 |
|---|---|
| 同一运营方内部的包（例如领域接入、软件开发，见 [组织边界](../../design/organization-boundaries.md)） | 任何一方产生的证据（验收回执、构建记录、试装结果）另一方直接引用并信任，**不重复验证**。证据只需记录由谁、在哪个工具链上产生，便于追溯。 |
| 外部组织的包（客户领域） | 关键证据必须由 Host 的 L1 扩展产生并签发，包代码不能自证；接收方在接单、回报时由 Host 核验证据，不接受对方包自报的结论。 |

信任级别由入口声明并由运营者在发布入口时确认，写进委托台账；Host 只按级别执行规则，不理解证据内容。

## 4. 目标分层

| 层 | 负责 | 不负责 |
|---|---|---|
| L0 Host 核心 | 入口发布、委托发出、schema 校验、转发、台账、回报审阅；按入口声明执行"接单检查/回报检查"；证据记录的存储、引用和信任级别执行 | 任何具体协议的字段和步骤 |
| L1 扩展 `engineering.domain-package/1` | 有特权、需要意图先行的动作：源码导出、标准页生成、沙箱构建、隔离 Host 跑验收用例、签发和核验回执、签名 | 何时做、对谁做、验收标准是什么 |
| L2 领域包 | 协议本身：入口合同 schema、服务类型及含义、验收标准格式、哪些步骤在哪个工作流里执行、回报格式 | 直接执行特权动作 |

这与现有 `engineering.git/1` 的模式一致：L1 提供 Git 能力给 L2 worker，L2 通过钩子决定分支命名和 PR 内容（[领域平台架构](../../design/domain-platform.md)）。

## 5. 改造步骤

### D0 责任盘点（不改代码）

逐函数列出 §1 表中代码的职责，标 L0 / L1 / L2，并为每项写出现有回归测试。产出 `INVENTORY.md`。已知归类：

- L0：`delegation.rs` 的台账、入口发布、接单准入的通用部分；`release/decisions.rs` 的签署与撤回；发布闸和排空。
- L1：`handoff.rs` 的源码导出、受管构建、签名；`standard_service_page`；`release/service_trial.rs`、`batches.rs`、`holdout.rs` 的隔离 Host 运行；回执签发与核验。
- L2：`handoff/contract.rs`、`acceptance.rs`、`release/acceptance_criteria.rs`、`case_files.rs`、`coverage.rs`、`impact.rs`、`retests.rs`、`feedback.rs` 里的字段、规则和判定。

### D1 通用委托核心增加检查钩子和证据（L0）

1. 入口增加三项声明：`trust`（`internal` / `external`）、`admission_checks`、`report_checks`。检查是工具引用，Host 在接单和收到回报时自动执行，结果作为证据记录写入台账，失败即拒绝该步。
2. 新增证据记录：`{kind, digest, issuer（扩展或包）, toolchain, subject}`，可被同一委托链上的任意一方引用。`internal` 入口直接接受被引用的证据；`external` 入口只接受 L1 扩展签发且核验通过的证据。
3. 删除按入口名判断的分支（`handoff::managed`、`SERVICE_ENTRY` 比较）之前，先让新钩子覆盖它们（见 D4）。

验收：通用委托的现有测试全过；新增"内部入口引用对方证据不重跑""外部入口拒绝包自报证据"两组测试。

### D2 L1 扩展 `engineering.domain-package/1`

把 D0 中标 L1 的能力搬进扩展 crate（与 `engineering.git/1` 同级，`crates/engineering`），以工具和 worker 效果两种方式提供：

| 工具 | 来自 |
|---|---|
| `domain_package.export_source` | `handoff.rs` 源码导出 |
| `domain_package.service_page` | `standard_service_page` |
| `domain_package.build` | 受管构建、签名 |
| `domain_package.trial` | `service_trial.rs`、`batches.rs`、`holdout.rs` 的隔离运行 |
| `domain_package.receipt.issue` / `verify` | `handoff/receipt.rs`、`release/receipt.rs` |

每个工具声明副作用语义（意图先行、可重试性），签名密钥只在扩展进程内可见。

验收：扩展单独测试；用工具组合重放第 9 轮的候选核验和受管构建，产物字节一致。

### D3 协议搬进领域包（L2）

1. **软件开发包**声明入口合同：`package-delivery/change/repair` 三类服务的数据 schema、回报格式；`delegation_entry` 由包自己的入口定义解释，Host 不再写死名称。
2. **领域接入包**：H1 合同字段变成接入包的实体 schema；验收标准由接入工作流的步骤生成（调用 L2 处理器 + L1 工具），不再由 Host 从 H1 写出；`verify_delivery → build → acceptance` 由接入工作流按信任级别调用 L1 工具或直接引用软件侧证据。
3. 两个包都在 `requires.extensions` 声明 `engineering.domain-package/1`。
4. 生产者和检查者规则同源：入口合同和验收标准的规则写进两包的技能和 SDK 规则。
5. **服务定义位置规范化。** 唯一位置是 `<包根目录>/services/<服务短名>/service.json`（包结构 v3；包根目录即 `domain.json` 所在目录，委托里的 `implementation_context.package_path`）。现状：两个内置包已是 v3，打桩日报包仍是 v2（服务内联在 `domain.json` 的 `services[]`）。做法：SDK `check` 对新交付和改动服务的交付要求 v3，v2 只在"未改动服务原样保留"时允许；首次修改 v2 包时由 `devdesk-domain migrate --to v3` 迁移；技能写明这一位置。

验收：两包在新路径上跑通第 9 轮同样的需求，H1/H2/H3、候选核验一次、受管构建采纳回执、只排空被替换服务等现有改进全部保持。

### D3b 开发者用同一套检查自检

第 9 轮候选核验连续失败三次（`entity_types` 内联、定义字段名、封套格式），共同根源是开发者看不到、也跑不了平台的检查：开发容器里没有 SDK，`devdesk-domain check` 无法运行，只能等合并后的候选核验报错，每次往返要走完实现→评审→回归→发布一整轮。另一个原因是经理转述候选核验报错时丢失了准确信息。

1. D2 的 L1 工具同时开放给开发者 Agent：`domain_package.check`（生成标准页 + SDK check + build，不签名）和 `domain_package.trial`（在隔离 Host 跑公开用例），与候选核验同一实现、同一工具链。开发者交付前必须调用一次，结果作为证据附在交付里；内部入口下，候选核验可直接引用这份证据（§3）。
2. 候选核验失败时，平台把检查器的原始报错（字段路径、违规键、期望形状）作为结构化证据原样交给返工步骤，经理只能附加说明，不能替换。
3. 技能和 SDK 规则写明：协议形状以检查器为准，交付前必须通过 `domain_package.check`。

验收：用第 9 轮三次失败的输入重放，开发者在本地检查即发现问题，候选核验一次通过。

### D4 迁移与删除

1. 新入口命名为 `sdk.domain-package.v3`（走新路径）；`v1/v2` 保留旧代码直到所有在途委托排空。
2. 回归：回执复用、R10 增量交付、修复委托、跨根复用、驱动模式矩阵、第 9 轮端到端验收。
3. 在途清零后删除 `handoff*` 中的业务代码和 `release*` 中已迁移的部分，Host 只剩 D1 的通用核心。

### D5 文档与架构守卫

更新 `docs/design/domain-platform.md`、`organization-boundaries.md`、SDK 规则和两包技能；在 `check-architecture.sh` 增加守卫：Host 核心不得出现具体入口名和服务类型名。

## 6. 风险

| 风险 | 处理 |
|---|---|
| 回执和工具链绑定在迁移中失配 | 新旧入口并存，在途委托只在旧路径完成；新路径的回执格式带版本 |
| 搬动约 1 万行代码引入回归 | 每一步先补齐现有行为的测试再搬；D2 用第 9 轮真实输入做字节一致性重放 |
| 内部信任被外部包冒用 | 信任级别由运营者在发布入口时确认并写入台账；外部入口的证据只认 L1 签发 |
| 领域包自定义协议过于自由 | 入口声明的检查只能引用 L1 工具和本包处理器；Host 统一执行、记录、拒绝 |

## 7. 不做

- 不放开领域 worker 的网络、文件系统和进程能力（§2 第 3 点）。Agent 容器权限按 §2.1 的两项配置管理，不在本计划范围。
- 不改变单 Host 部署形态；多 Host 拆分见 [多机多进程水平扩展](../multi-host-scale-out/PLAN.md)。

## 8. 实施状态（2026-12-21）

| 步骤 | 状态 | 落点 |
|---|---|---|
| D0 | 完成 | [INVENTORY.md](INVENTORY.md) |
| D1 信任级别 | 完成 | 入口 `trust`（运营者发布时声明，默认 external）；接收时写入来源票 `entry_trust`；`internal` 入口跨平台升级仍采纳对方验收回执，`external` 要求工具链逐项一致（`release/receipt.rs`） |
| D1 检查钩子 | 部分 | 未做"入口声明 admission_checks/report_checks 引用工具"；检查仍由协议模块的 `admit`/`attach` 执行 |
| D2/D4 协议边界 | 完成 | `domains/protocol.rs` 的 `DeliveryProtocol`；通用委托代码不再按入口名分支，`handoff/protocol.rs` 实现领域包协议（v1 构建、v2 服务两种形态） |
| D2 独立 L1 crate | 未做 | 导出、构建、试装同时访问来源和受托两个项目，现有 `PlatformExtension` SPI 只面向单项目；需先设计跨项目扩展 SPI |
| D3 服务类型 | 完成 | `service.json` 的 `delegation_kind`（与 `delegation_entry` 同时出现，Host 与 SDK 都校验）；发布入口时 Host 从包派生 `service_kinds`；H1 合同按类型而非服务名后缀判断；修复以 `data.defect`/`repair_of` 识别 |
| D3 协议搬进包 | 未做 | 合同字段和验收标准仍由 Host 内协议模块解释 |
| D3b | 部分 | 开发容器内可运行 `devdesk-domain check`（SDK 只读挂载、镜像带校验依赖）；候选核验原始报错原样交给返工（`platform_refusals`）。未做独立 `domain_package.check` 工具 |
| D5 | 完成 | `check-architecture.py` 的 `delegation_protocol_errors` |
