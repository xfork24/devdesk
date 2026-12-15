# 电商示例退役与三包发行记录

2026-12-15，按[验收方案 E1–E4](ACCEPTANCE.md#电商退役验收)记录本轮基本检查。原始样本清单见基线提交 `73b68359`。正式联合验收单独记录，以下结果不代表生产放行。

## 清理范围

移除 `plugins/ecommerce-outbound/` 的 120 个跟踪文件、专属 ZIP、插件手册、独立处理器测试和原浏览器目录。默认构建、Web 依赖审计、样式、制品、SDK 及发行 CI 均已移除该产品依赖。历史方案、已发布验收记录及基准快照保留原始语境。代码量工具保留原路径的历史扣除规则，退役减少量计入 `excluded_deletions`，不得折算成平台精简成果。

未在任何用户数据集上执行卸载、项目改名、删除或迁移。旧安装继续按原包身份和冻结记录读取。新发行仅有软件开发、领域接入、打桩日报三个包，均须按部署策略安装、激活和授权。

## 原验收到新入口的对应关系

| 原用例 | 保留的能力与新入口 |
|---|---|
| 纯 L0 Host、零扩展安装、缺失处理器与扩展拒绝、目录结构 | [无界面夹具](../../../tests/fixtures/intake/build.py)由公开 SDK 从来件登记模型临时生成。[纯 Host 测试](../../../crates/host/src/workspace/pure_l0_host_tests.rs)和 [Rust 集成测试](../../../crates/adapters/tests/intake.rs)均不读取预制 ZIP |
| 原三段业务串联、并发目录更新、输入来源与提交 | 来件登记以真实 SDK Worker、项目实体输入、条件跳过、人工确认、返工、关联回执、并发修改和重复启动验证。跨重启恢复与取消由 [v65 实体测试](../../../crates/adapters/tests/v65_entity_recovery.rs)覆盖。保留 [5000 条索引和接入模板](../../../crates/adapters/tests/phase4_l2_capabilities.rs) |
| 批量审阅、繁忙项目隔离、强制停用、卸载删除和重新导入、侧栏与分页 | [来件浏览器用例](../../../tests/browser/kernel/intake.spec.ts)保留签名授权、二次确认、重装保留项目和在途执行、侧栏宽度及游标往返 |
| 取消重开、讨论、目录、审批交接、工作台 | [父桥沙箱](../../../tests/browser/kernel/domain-sandbox.spec.ts)与 [Kit 页面](../../../tests/browser/kernel/domain-workbench.spec.ts)覆盖跨浏览器查看执行、取消后重新发起、讨论和设置。生产包的人工签署保留[工作流审批测试](../../../tests/browser/software-development/workflow-approvals.spec.ts) |
| 审核启动失败、自动移交、人工补充、步骤重试与既有输入复用 | 由[通用调度测试](../../../crates/adapters/tests/orchestration.rs)中的启动阻塞后续办、人工输入跨版本、已提交动作中断接管等场景和 [v65 恢复测试](../../../crates/adapters/tests/v65_entity_recovery.rs)承接 |
| 店铺资源 CRUD、库存阻塞、发货追踪、质检、销售单修正、经理下单和 13 个业务处理器的专有断言 | 退役实物库存、异常物流、扫描轨迹、订单规则及其旧版特化页面。实体更新和作用域由通用实体测试覆盖，Worker 业务拒绝和交互由[来件处理器](../../../tests/entrypoints/intake_handlers.mjs)与 Rust 工具执行覆盖 |
| 多领域、存储、Worker 复用及并发容量 | [HTTP 合同](../../../tests/entrypoints/http_contract.py)使用独立无 UI 包。Docker 命名与缓存测试不再依赖产品。 [事件容量脚本](../../../tests/performance/browser-event-capacity.mjs)仅变更第二个包和交互选择器，保留两个浏览器上下文、五个页面、断线及隔离断言 |
| SDK、构建、复建、签名 | [三包清单](../../../scripts/release/domains.json)、[来源核查](../../../scripts/release/domains.py)、[拒绝反例](../../../tests/entrypoints/domain_release_set.py)和[联合发行](../../../.github/workflows/domain-release.yml)覆盖独立来源和完整性。来件夹具始终位于测试目录 |

## 基本检查

本地证据位于忽略目录 `review/domain-services/retirement/`。

| 项目 | 本轮检查结果 |
|---|---|
| E1 | 纯 L0 1 项、来件 Rust 集成 3 项、5000 条索引 1 项、Docker 名称 1 项通过。见 `l0.log`、`rust.log`、`dockernames.log`。未做全新仓库的全量测试 |
| E2 | 12 条针对性浏览器路径初跑 9 条通过，修正夹具所需权限、工作台定位及取消对话框后其余 3 条通过。见 `initial.log` 和 `focused-rerun.log`。后补侧栏与分页用例、HTTP 和容量矩阵待统一回归 |
| E3 | 三个候选 ZIP 的标识、版本、来源和载荷核对通过。日报重复构建逐字节一致。用一次性密钥在副本上签名和验签，原载荷摘要保持一致。漏包、混入旧电商 ZIP、重复签名输入、错误来源回执和错误检出均被拒绝。见 `current/verified.json`、`current/signed.log`、`current/legacy-rejected.log`、`current/independent.log`。本轮使用本地开发中的两个包和已提交日报，正式签名及远端发布均未执行 |
| E4 | 新 Host 的全新数据集安装列表为空。旧 Host 安装基线 ZIP 0.1.21，创建合成项目、订单与排队执行。退出后在项目目录放置样本文件并复制数据集，使用新 Host 打开副本。数据根目录指向副本，包摘要、项目、订单内容、执行标识、排队状态及样本文件摘要均一致。见 `e4.json`。当前入口与产品引用扫描清除，历史度量规则及其断言保留 |

E4 的旧包取自 `73b68359`，使用本机改造前已构建的 Release Host 和改造中的 Debug Host。两者 SHA-256 均在记录中。临时 Host 仅监听本机，沿用 HTTP 合同测试的 Node 直连 Worker，未启动外部履约。测试销毁合成数据集，复查脚本保留在本地证据目录 `historical-check.py`，不将旧 ZIP 或专用依赖带回当前测试集。

## 复测命令

在仓库根目录执行，使用仓库工具链和已解压的依赖。外部仓库应当检出清单中的精确提交，联合构建不能依赖开发机目录猜测。

```bash
python3 tests/fixtures/intake/build.py target/web/intake-service.zip
python3 tests/fixtures/intake/build.py target/web/intake-register.zip --ui
cargo test --locked -p devdesk-host --no-default-features pure_l0_host
cargo test --locked -p devdesk-adapters --features test-fixtures --test intake --test phase4_l2_capabilities
node --test tests/entrypoints/intake_handlers.mjs
npm --prefix web run test:e2e -- kernel/domain-sandbox.spec.ts kernel/intake.spec.ts
export DEVDESK_REPORT_SOURCE=/path/to/chec-integration-test
export DEVDESK_RELEASE_OUT="$(mktemp -d)"
./scripts/release/package.sh software-development domain-onboarding pile-driving-report
python3 scripts/release/domains.py verify "$DEVDESK_RELEASE_OUT"
python3 tests/entrypoints/domain_release_set.py "$DEVDESK_RELEASE_OUT"
```
