# 版本依赖审查

2026-12-17。范围包括 Host/SPI、Core 配置与会话、领域包登记和升级、SDK、Web 目录读取、启动与发布脚本，以及此次 CI 失败的测试。

## 已修复

| 位置 | 原行为 | 新行为 |
|---|---|---|
| `sdk/domain/lib/package.mjs`、`sdk.mjs`，`crates/spi/src/protocol/domain_protocol.rs` | 构建时默认填入当前 Host 版本，SDK 与 Host 都按产品小版本拒绝包 | SDK 不生成 Host 发行版本要求。旧 `requires.host` 兼容读取为元数据；准入检查包格式、领域协议和实际需要的 Handler、扩展组、RPC |
| `crates/adapters/src/domain_packages/registry.rs` | `(id,version)` 唯一索引拒绝相同版本号的重建 | 内容摘要唯一，保留每个构建的归档。自动迁移旧登记表，已启用和冻结的摘要继续有效 |
| `domain_packages/{extension,service_upgrade,release_gate}.rs` | 即使已有确切基线摘要及授权，也强制包版本号递增或不同 | 核对包身份、基线和新构建摘要、业务范围、契约及授权，包版本标签不阻塞合法更新 |
| `sdk/domain/lib/model-revision.mjs`、`team-extension.mjs` | 配置修订更新还要求修改包版本；采用时重复比较包版本标签 | 逻辑配置修订继续递增，移除包小版本限制；采用仍核对当前默认内容与原有配置授权 |
| `web/src/sdk/catalog-pages.ts`、`kit/configuration-state.ts` | 分页读取中目录更新即抛错 | 废弃已读旧页并自动从第一页重读，最多四次；不同代次的记录不会混合 |
| `crates/core/src/workflow/execution/configured_workflows.rs` | 配置保存依赖整个项目元数据修订，项目改名等也触发冲突 | 新客户端用 `source_configuration_id` 比较配置自身。保留对并发配置编辑的拒绝，旧客户端保留原合同 |
| `crates/core/src/configuration/catalog/builtin_defaults.rs` | 默认选择始终沿用包里的确切修订 | 未配置项目按同身份最新已发布且有效的修订采用；已保存项目配置和已启动工作沿用其确切选择；Role 端口键取自所选流程闭包，独立发布 Role 不会破坏绑定 |
| `crates/core/src/session/agent_output.rs` | 附带尾注的已完成响应仅在恰有三个字段时可解析 | 允许重试处置等附加字段，仍核验状态、摘要和输出结构 |
| `scripts/dev/start-devdesk.sh`、`tests/entrypoints/domain_release.mjs` | Web 归档名及验收断言写死 `0.6.0` | 启动时从本地归档选择最近构建，可显式指定；验收读取 Cargo/Web 的实际发行版本 |
| `scripts/release/sign-domains.sh` | 签名输入数量写死 | 从已核验的本仓发行集合推导数量，继续拒绝漏包或重复输入 |
| `tests/entrypoints/http_contract.py` | 假定出厂目录保留紧邻的上一修订 | 优先使用保留历史；没有历史时生成独立且不冲突的基线夹具，并统一改写引用 |
| `crates/adapters/tests/support/decision_principals.rs` | 固定数组下标识别流程操作 | 按操作键递归定位，支持阶段内嵌操作 |
| `web/src/kit/DshProviderSettings.tsx` | 后端不可用时要求升级已移除的凭据助手 | 按当前 Host 钥匙串访问方式提示检查签名及授权 |
| `web/src/core/workbench-domain.ts` | Web Kit 必须与 Core 的 `major.minor` 完全相同 | 按公开 API 主版本检查；制品热加载测试使用不同套件小版本 |
| `sdk/domain/lib/domain-model.mjs` | Host 发行标签参与配置生成摘要，重建时产生无关的配置差异 | 编译摘要排除 Host 发行元数据，生成默认配置不再写入 `sdk_version`；业务升级依赖比较同样忽略旧 `requires.host`，默认配置比较忽略这两项生成诊断元数据 |
| `crates/adapters/src/runtime/runtime_recipe.rs` | npm 脚本策略仅接受写死的 `11.16.0` | 使用配置中的安装版本；安装后探测实际 `strict-allow-scripts` 能力，缺失时在执行目标包脚本前失败 |
| `sdk/domain/lib/report-package.mjs`，委托验收夹具 | 报表升级要求包版本标签不同，材料工具修订写死 | 根据目标 SDK 选择已提供的材料能力；历史规则按工具身份和内容核验；配置修订递增但包版本标签可相同；委托夹具查询 SDK 当前工具 |

| `web/src/sdk/configuration-client.ts`、软件项目设置 | 把领域存储路径当作整个数据集身份，或因目录版本变化重新挂载设置页 | 仅工作区读取更新数据集身份，目录更新刷新读取，保留草稿、预览及保存回执 |

## 保留的校验及原因

项目显式保存的 `identity:revision` 及其引用闭包继续使用确切内容。运行中的工作、会话和历史回放读取已冻结配置与包摘要。发布新修订本身不会改写旧输入。修改同一配置修订的正文仍视为内容冲突，应发布新的配置修订。

`format`、`domain_protocol`、扩展组 `/1`、逻辑服务版本与 JSON/SQLite Schema 版本描述数据结构或调用协议，不能用产品小版本代替。兼容协商继续拒绝真正缺失的能力或无法读取的格式。

资源修订、领域 epoch、工作控制代次、审批摘要和租约用于并发写入、权限撤销及幂等恢复，不是产品小版本。Agent 实例的 head 检查针对实例显式换绑和停用；发布新 Agent 定义修订不会自动换绑已冻结的实例。这些检查继续防止过期操作覆盖新决定。

依赖锁文件、工具链版本和权限资产摘要用于复现构建或执行已经选定的运行环境，不作为领域包之间的小版本兼容门禁。

## 验证状态

最终命令、结果和远端提交见同目录 `PLAN.md`。审查结论不代表所有外部 Harness 或历史生产数据均已进行真实升级验收。

脚本策略能力的定义参考 [npm 配置文档](https://docs.npmjs.com/cli/v11/using-npm/config/#strict-allow-scripts)。回归执行实际生成的安装 shell，模拟能力存在与缺失，核对目标包安装是否被阻止。
