# DevDesk 架构审核复核

复核日期 2026-12-11，基线 `main` 的 `49ea2893`。已通读本地 `review/architecture-review-2026-12-11.md` 与配套 `review/evidence-notes-2026-12-11.md`，下文按原报告编号记录独立判断。五份计划均待实施。

## 总体判断

- 保留现有执行原则。平台交付有声明的生产者和来源证明，完成条件读取封存事实，人工决定校验 actor 和执行上下文，外部操作具备先记录意图、事务外执行、回收结果的实际实现。在所核路径上这些设计有源码依据。控制面会话身份、运行时共享目录和跨版本存储分别承担另外三种责任。见 [交付封存](../../../crates/core/src/workflow/workflow_outputs.rs#L475)、[完成事实](../../../crates/core/src/workflow/workflow_facts.rs#L102)、[人工治理](../../../crates/core/src/entity/human_governance.rs#L98)、[启动恢复](../../../crates/core/src/bootstrap_recovery.rs#L1)。
- 领域中立的结论有依据。七个 crate 的依赖守卫与工程词汇守卫通过，两个领域包有独立制品路径。单 Host、分项目 SQLite、短事务与共享失效尾流仍适合现有产品形态。容量验收应先归因到浏览器连接、业务查询或后台调度，再决定底层改动。见 [工作区](../../../Cargo.toml)、[领域平台](../../design/domain-platform.md)、[并发验收合同](../single-host-concurrency/ACCEPTANCE.md)。
- Git/测试执行的确切版本核对、默认 iframe、按轮次校验的工具桥和先验签后安装均值得保留。源码排查未发现报告所列的显式 HTML 执行点，这项排查只证明其搜索范围。测试容器的只读工作区和无网络也需要与附加挂载一起判断。Linux 嵌套 seccomp/AppArmor 属有意取舍，本轮依据仓库策略复核。见 [工具桥](../../../crates/adapters/src/harness/bridge.rs#L371)、[归档验证](../../../crates/adapters/src/domain_packages/package.rs#L55)、[嵌套过滤策略](../../../permissions/backends/docker/seccomp/nested-v1.json)。

## 逐项判断

| 编号 | 复核判断与影响范围 | 依据 |
|---|---|---|
| 1 | 高优先级成立。当前本地签发的是进程级会话 Cookie，普通公共命令在内核获得 `Human` actor。原报告实测了 macOS Docker Desktop 的只读调用，人工写入是由共同入口推导的影响；Windows、Linux 及不同代理配置的实际可达性需分别验证。显式令牌是现有短期缓解。 | [HTTP 准入](../../../crates/host/src/main.rs#L104)、[公共调用上下文](../../../crates/core/src/invocation.rs#L146) |
| 2 | 高优先级成立。生产数据集缺省使用共享可写缓存，环境覆盖路径还可能扩大共享范围，Harness 和 Tests 都使用这套挂载。源码证明存在跨项目、跨容器用途的可写边界；各包管理器受影响的实际程度与运行时后果仍待验证。 | [数据集默认缓存](../../../crates/adapters/src/harness/docker.rs#L609)、[运行时缓存挂载](../../../crates/adapters/src/harness/docker.rs#L1216) |
| 3 | 当前 v64→v65 的项目库和全局讨论库恢复缺口成立，源于上一轮明确的直切选择。受影响的是跨不兼容 schema 的升级。历史上已实施过项目库 60→61 显式迁移。报告称当前 Host 还能运行全局库 `storage upgrade-global`，但 `b97f893f` 已移除该入口和脚本，运行文档和测试成功提示仍有旧文字。HEAD 兼容旧归档目录名，SQLite 版本仍受当前门禁约束。 | [直切记录](../platform-hardening-and-ecosystem/EXECUTION.md#phase-1-工程账本与-v65-门禁)、[历史迁移](../project-payload-storage/EXECUTION.md#已实施)、[当前 Host CLI](../../../crates/host/src/main.rs#L916)、[全局库版本检查](../../../crates/adapters/src/configuration/catalog.rs#L39)、[当前测试输出](../../../tests/entrypoints/dataset_protocol.py#L99)、[归档目录](../../../crates/adapters/src/lifecycle/feature_pack/mod.rs#L72) |
| 4 | 两层目标白名单均未实现，外层 Harness 容器依然需要模型连接。报告把这点概括为工具出站全开，范围过大：Codex 原生配置可禁用工具网络，受限 DSH 在特定文件及工具策略下也支持工具禁网。 | [权限校验](../../../crates/adapters/src/security/permissions.rs#L238)、[Codex 网络配置](../../../crates/adapters/src/security/permissions.rs#L439) |
| 5 | 成立于匹配条件的 HTTP/1.x 浏览器 SSE。4 个槽在进程级分配，8 秒竞争逻辑提供轮转，多个标签页和 iframe 会争用。应用级订阅与 HTTP 物理连接需要一起测；继续保留共享尾流。 | [SSE 预算](../../../crates/host/src/event_hub.rs#L13)、[iframe 事件订阅](../../../web/src/core/DomainSandboxHost.tsx#L256) |
| 6 | RPC 检查失败已复现。缺失字面量用于内部 Coordinator 的记账操作，应按相邻内部名称记入 `non_methods`，并确认公共入口不可分派。可以证明当前脚本和 CI 配置的缺口，仓库远端规则及该次合入过程未经核实。 | [内部操作](../../../crates/core/src/workflow/controller_runtime.rs#L243)、[清单分类](../../../crates/spi/src/rpc_contracts.json#L2840)、[CI](../../../.github/workflows/rust.yml#L49) |
| 7 | 请求路径存在锁解包，锁被持有写入时发生 panic 后，同一锁上的请求可能连续失败。先修工作区、领域沙箱租约和领域注册等高影响状态，并按锁内不变量决定是丢弃、重建还是返回错误。115 是原报告统计值，优先级依据请求路径和影响面。 | [工作区读锁](../../../crates/host/src/main.rs#L66)、[沙箱租约锁](../../../crates/host/src/domain_sandbox.rs#L202) |
| 8 | 维护成本的观察成立，拆 `Engine`、取消所有端口默认值、全量切换错误码和生成 Agent 矩阵的依据不足。`Engine` 已按职责分模块，驱动已有显式 capability，`Error::error_code()` 已能类型化控制分支，外部错误仍需保留原字符串。用重复故障或变更耦合证明具体调整的收益。 | [Engine 状态](../../../crates/core/src/lib.rs#L411)、[端口](../../../crates/core/src/ports.rs)、[驱动能力](../../../crates/spi/src/driver_capabilities.rs)、[错误接口](../../../crates/domain/src/lib.rs#L197) |
| 9 | 官方领域 ZIP 的发行签名缺口成立。当前信任分级照常起作用，未获信任的内联贡献会落到 iframe，严格签名模式可拒绝安装。引入一方签名时分别评审发布者信任和内联权限。 | [安装信任](../../../crates/adapters/src/domain_packages/registry.rs#L321)、[UI 隔离](../../../crates/adapters/src/domain_packages/lifecycle.rs#L118) |
| 10 | 成立。两个领域前端没有受跟踪 lockfile，独立构建 Job 使用 `npm install`。需同时验证仓库内打包及稀疏检出后只用独立 SDK 的路径。 | [独立领域构建](../../../.github/workflows/domain-release.yml#L66) |
| 11 | Actions 可变引用、归档级来源证明和流水线依赖审计缺口有依据。macOS Host 已有条件执行系统代码签名，所以报告的「制品只有 `.sha256`」应限定为面向消费者的发布归档证明。 | [打包](../../../scripts/release/package.sh#L74)、[macOS 签名](../../../scripts/platform/macos/sign-macos.sh)、[发布工作流](../../../.github/workflows/domain-release.yml) |
| 12 | 正式容量合同未闭环，索引表述过度。报告漏读了同一行引用的 Node 生态契约，后者确有 100 HTTP/SSE 客户端用例。现有性能记录也有 100 协议客户端和浏览器诊断。应以真实浏览器、持续工作流和独立发生器的正式矩阵判断。 | [Node 生态契约](../../../tests/entrypoints/phase5_ecosystem_contract.mjs#L223)、[本机诊断](../workbench-storage-performance/VALIDATION.md#正式容量验收状态)、[正式合同](../single-host-concurrency/ACCEPTANCE.md) |
| 13 | 策略副本漂移成立，报告写错了回退方式。无绑定分支在 profile 里显式写 `/opt/devdesk/dsh-policy/index.mjs`，同时写入宿主编入的 runner。镜像清单列出 `tool-policy.mjs`，最终镜像内的解析关系和生产可达性仍需确认。建立唯一来源，并核对两条路径的生效资产。 | [运行时 profile](../../../crates/adapters/src/harness/runtime_workers.rs#L399)、[权限 profile](../../../crates/adapters/src/security/permissions.rs#L449)、[镜像清单](../../../kernel/core/harnesses/builtin-harness-dsh-multi-provider-v2.json) |
| 14 | 成立。实数是 94 个核心源、48 个工具（42 平台、6 原生）、13 个 HTTP 路由，旧库门槛是 v64。`docs/plans` 索引有三个失效引用，现有检查只扫现行文档集合。适合校验当前索引与生成的数字，历史记录保留当时的状态。 | [核心清单](../../../kernel/core/manifest.json)、[路由](../../../crates/host/src/main.rs#L1169)、[文档检查](../../../scripts/check/check-docs.py#L58) |
| 15 | CSP 过宽成立，属于纵深防御。现有跨源 Web Core 请求之一是用户主动连接内核的 discovery，应先为这条路径及开发模式定合同。模型连接走 Host/Harness，把模型域名加进浏览器通用 CSP 缺乏依据。 | [Host CSP](../../../crates/host/src/main.rs#L167)、[Web 内核发现](../../../web/src/kit/KernelConnection.tsx#L37) |
| 16 | 登录尝试未限速成立，优先级低于会话签发和主体分离。远程或代理模式的限制须有界，失败计数不能被用来锁死本机正常访问。 | [会话签发](../../../crates/host/src/main.rs#L201) |
| 17 | 浏览器预算只作用于特定 HTTP/1.x 请求，其他传输仍缺少明确准入预算。旧式历史事件流存在每连接轮询，tail 已共享后台读。保留精确历史重放，按认证主体和资源消耗限制旧式兼容入口。 | [浏览器判定](../../../crates/host/src/event_hub.rs#L32)、[旧式轮询](../../../crates/host/src/main.rs#L773) |
| 18 | 属条件性政策缺口。受保护分支通过 GitHub 以当前凭据合并，结果取决于该凭据和仓库规则。源码证明 Host 没有单独保证发布身份无旁路，无法据此断言某个现有仓库实际放过了门禁。 | [交付合并](../../../crates/engineering-adapters/src/github_delivery.rs#L536) |
| 19 | 成立且范围略大。旧路径的 `head`、`base` 查询参数均直接拼接，首次创建前查找与丢回执后的核对都会走列表。应复用查询编码并保留准确匹配、意图与回执核对。 | [旧路径](../../../crates/engineering-adapters/src/github.rs#L335)、[新路径](../../../crates/engineering-adapters/src/github_delivery.rs#L350) |
| 20 | 回退顺序成立，调试文件来源需显式启用。自动化交付应锁定来源及版本，回执可记录安全的来源、主体与凭据修订。CLI/环境回退是否继续供本地使用是配置政策，建议保留显式选择。 | [凭据选择](../../../crates/engineering-adapters/src/github_auth.rs#L81) |
| 21 | 注释精度问题。文中的 prefix 紧邻可选 `--allow-network`，冻结 profile 确实提供这个前缀，其余参数由 DSH 提供。随资产统一澄清即可。 | [DSH runner](../../../permissions/backends/dsh/bwrap-runner.sh#L8)、[profile 参数](../../../crates/adapters/src/security/permissions.rs#L481) |
| 22 | 仅 Harness 在构造遮盖时可能创建原先不存在的目录；部分文件名有例外。对多数已初始化工作区影响有限。约束物化操作局限在租约和 Host 临时目录，同时维持挂载保护。 | [保护路径物化](../../../crates/adapters/src/harness/docker.rs#L1472) |
| 23 | 成立。多处按首个 `#[cfg(test)]` 截断，会把后续生产项一起略过。应修复项目级过滤并用中置测试项验证，同时复查使用同类过滤的 RPC 清单检查。 | [架构扫描](../../../scripts/check/check-architecture.py#L42)、[RPC 扫描](../../../tests/entrypoints/rpc_contract_inventory.py#L34) |
| 24 | 自建 Ed25519 验证成立，领域包和外部 L1 扩展均用到了它，源码发现本身不足以认定有可利用缺陷。适合和发行签名一起迁移到审查过的库，保留两套规范化签名载荷和验签合同。 | [签名实现](../../../crates/adapters/src/domain_packages/signature.rs#L170)、[L1 验签](../../../crates/adapters/src/extensions/external_extensions/mod.rs#L275) |
| 25 | 测试覆盖的倾斜有依据。按跟踪的 `.spec.ts` 文件计数为软件开发 33、内核 4、电商 1。仍有 Node 边界与 SDK、Rust、真实 Host 合同等分层覆盖。补明确缺失的隔离和恢复断言；真实模型与 GitHub 验收继续通过授权的发布场景运行。 | [测试索引](../../../tests/README.md)、[浏览器用例](../../../tests/browser) |
| 26 | 可信会话描述偏强，归入第 1 项。当前 `/shutdown` 仍需会话 Cookie 与实例及生命周期前置条件，HTTP 层缺少的是独立可信主体。 | [HTTP 准入](../../../crates/host/src/main.rs#L127)、[停机入口](../../../crates/host/src/main.rs#L785) |

## 实施顺序

跨计划的开工顺序、共同修改点和联合验收条件见 [执行总览](PLAN.md)。

| 顺序 | 计划 | 范围 |
|---|---|---|
| 第一批 | [运行时与 Host 信任边界](runtime-trust/PLAN.md) | 1、2、4、13、15、16、21、22、26。先收紧会话和可写缓存，随后落地受控出站。 |
| 第一批的合入门禁 | [发布与合入门禁](release-integrity/PLAN.md) | 6、9、10、11、14、18–20、24。先恢复 RPC 检查，随后可复现构建、可信发行和工程发布。 |
| 下一次不兼容升级前 | [项目及讨论历史兼容](storage-compatibility/PLAN.md) | 3。先保证 v64 数据可恢复，同时修复全局库 v24 的升级指引与验收。 |
| 可独立开展 | [浏览器事件与容量验收](browser-capacity/PLAN.md) | 5、12、17。沿现有合同补浏览器与工作流联合验收。 |
| 有明确回归后分批 | [内核和 Host 可靠性](kernel-reliability/PLAN.md) | 7、8、23、25。以运行故障与清晰的所有权切口驱动调整。 |

本轮在当前源码复跑了架构守卫、文档守卫、四组 Node 测试（32/32）及 RPC 清单检查（唯一未分类字面量 `runtime.controller.finalize_replaced`）。生产 Host、Docker、GitHub 分支规则和正式 100 浏览器验收均未重新实跑。原评审的全量 Rust 数字和 Docker 观察仍归原报告。
