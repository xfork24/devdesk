# 第二轮实施与定向验收 · 2026-12-28

[本轮计划](PLAN.md) · [操作矩阵](CAPABILITIES.md) · [执行记录](../EXECUTION.md)

**状态　8 项已实施并通过定向验收。历史开发库兼容不作为上线前的门槛。** 第一轮提交 `fe82a5437`，第二轮沿用分支 `codex/devdesk-improvement-1228-01` 的工作区。没有操作当前生产数据、发布制品或合并分支。第三轮真实行业包、外部商户、隔离部署、容量和独立签认不计入本轮。

## 结果与证据

以下路径以本工作树的 `target/round2/` 为起点。原始日志和隔离夹具未提交，后续可用下列入口重建。测试使用 macOS arm64、本地开发 Host、独立进程的 Control 和 Runtime、Docker 隔离的 PostgreSQL 与对象存储。运行时随机密钥、代次、发布与请求标识会变化。

| 编号 | 判断与验证范围 | 证据 |
|---|---|---|
| D01、R01 | 已实现目标检查与开发专用路径。建模时未声明所需公开服务会拒绝并保留原输出，检查和构建拒绝缺授权或项目专用能力。合法构建与原 ZIP 字节相同。内核在派发前再判定动态组合 | `model/offered.json`，`children both`、`offer` 与内核用例 |
| R02 | 四项分歧按确认规则执行。必要子请求失败、子请求结束后拒绝、停住后取消均保留回归。实际对照含状态、错误、进度、子请求、文件、读写与外呼次数 | `final/parity/{found,records}.json`、`final/parity/gateway.json`、`dev-ocr.log`、`settle/saga-manual/manual.json` |
| C02 | 三类等待状态纳入 Schema、客户端联合类型与界面文案。分别对真实快照、feed 页、SSE 事件做 Schema 验证并核对同一事件。旧严格客户端需先更新，未知状态不视为终态 | `status/execution/waiting_agent.json`、`delegated/waiting_child.json`、`s3/S/waiting_signals.json` |
| D07 | 人工配置预览绑定可信主体、项目、候选、引用闭包、工作归属和影响。换人、替换候选、新增引用时拒绝。即时应用保留对象和提交版本守卫。计划采用项目运行配置时也校验预览，改进采用与回退对操作员返回个人摘要 | `configuration_changes`、`config-plan.log`。摘要表示当前授权上下文下的候选一致性，不能证明人阅读过正文 |
| D08 | 普通资源提交与领域源采用对同修订同内容幂等，异文返回 `source_revision_conflict` 并保留旧内容。内置 Codex 更名仍走持锁、核对旧值和摘要的专用维护路径，不开放普通覆盖权限 | `collision.log`、`configuration_changes`、`orchestration`。未对用户历史库执行迁移 |
| R08 | 开发账本仅允许 v5 业务写入，低版本升级。v6 在打开时拒绝，既有连接拿到写锁后也拒绝，验证无新业务行 | `services::store`、`states-upgraded.log`、`children-upgraded.log` |
| D09 | 开发保留直装，提供审阅摘要时核对，缺省不要求，未恢复逐文件强校验。登记与启用依据随事务追加，重开后按摘要取最近回执。受管切换与直装交错时阻断抢切。生产独立校验与发布回退通过 | `packages.log`、`release-R/release-status.json`、`release-F/release-distributed.json`、`u-signed-off/rolling.json` |

### 同包与反例

- 订单核对 `order-check.decide@1` 的 ZIP 为 `60659f58f35ecfc119a91555dfb5a5776a1122982229cab5c73853031988145f`，同包在开发和生产执行。仅对照样本，不代表正式行业首单。
- 项目专用包 `0f2266fa9caa55d41386067f30cf2ff129cf30813b088214144a5e3c195a7d51` 在开发读取已启用的另一包 `9de7cf87229ed4222c62b0f6d2686578ea924bc7056f68f2853eb39d411442f2`。生产报告服务、`baseline` 和 `query.domain.extension_targets`，拒绝部署。
- 生产分发样本 `intake-register@1.0.0` 的签名结论为 trusted。基线 `c3fbaa71975cfacfee75a20559413064146287571b4a0147f47a14c2eb1b3313`，候选 `14bc76bd653cd5c6fe27812baf976b592cd78102488bd9f5c3b184fc13754ba6`，契约 `8c15883a0b554527d60b12673b42819e9cb466f394f7c3230bd6b4baba3aec02`。签名不可信、契约不兼容拒绝。开发启用回执的 `domain_id_only` 只说明 ID 检查，通过的服务另列 `steady_services`。旧安装没有证据时不补造签名判断。

### 四条执行规则

1. 未声明业务操作两端均以 `failed / undeclared_operation` 结束，责任为 `package_author`，不可重试，写入和外呼均为 0。
2. 已生效进度在拒绝后仍为 `asked`。开发端 `detail.attempt.phase=refused` 仅供追溯。对照表不再按 Host 改写期望。
3. 生产合成 HTTPS 识别端点在回执丢失后经历 `blocked → cancelling → cancelled`。签名证明错误不放行，重启后核清，无再次发送或取消。两单共 16 次裁剪请求。开发侧外部测试报告包 c5 另验两次重启、有效与无效证明。两者使用不同业务夹具，未向真实供应商计费。
4. 已在取消的第二单试图认领第一单入账时被阻断。管理者处理后以 `failed` 结案，保留 10000 单位争议和责任人 lin，第一单原归属不变。此测试用本地目标模拟生产账本，开发端没有同类真实目标。

## 升级、回退与适用范围

旧手册指定的 `36d4076b0` 读取单行注册表。[第六次迁移](../../../../sql/runtime/006.sql)将清单和节点拆到各自行中。直接混跑到 v11 时旧 Runtime 持续上报 `prepared=[]`，两个发布版本均无可用节点，见 `u2/legacy-readiness.json`。不能从心跳推定可接管。直接用第一轮做旧库样本也不成立，因为该库已经有三项索引。

**维护者已确认** 当前无需兼容历史开发库，旧库按需停机迁移。第一轮到第二轮只验证相邻版本滚动升级。正式上线时保存首版基线，此后每次升级都要验证兼容性与平滑切换。两条演练使用隔离环境，不能据此宣称历史版本均可不停机升级。

- 早期 Host 先发布并受理排队请求，停掉全部旧进程再迁移。新增索引 3 个，原请求 `8b6979a5-6a11-41d5-8c41-d3b6e8e49c6e` 在新进程按原发布完成。
- 第一轮二进制 `4ec6314bec65b1c347a88cab3186a360062a8df46565f464a22f8085347a39da` 与本轮 `90905cb6230c28507fa667864eb73581c8425bb8de2d0f5f2a627272aa5ea1d9` 验证滚动升级。检查点前迁、回执重放、反迁、摘除和协议收缩，回退后新单恢复原版本，未迁挂单保持原绑定。独立 SQLite 目标共 5 次到达和 5 次生效，扣款与退款分别为 10000 和 -10000，未留占用。另以默认入口仅传第一轮基线复跑成功，见 `rolling-only/rolling.json`，不依赖早期旧库。
- 操作顺序为暂停不兼容受理，核对未决写入和可用旧制品，再按授权切换新单路由。保留在途绑定、配置、制品、审计和防重记录。数据库降级须从验证过的备份恢复并核清增量。恢复 Webhook 仍按第一轮逐个确认，禁止覆盖历史或让旧程序直接写新格式。

## 复跑与限制

按[本轮计划](PLAN.md)的命令运行。附加命令中三个 Host 使用独立构建。默认滚动演练只需上次交付和当前候选。下例额外设置可选的 `DEVDESK_LEGACY_HOST` 来复现开发旧库迁移。按实际路径设置环境变量，开发 OCR c5 需要外部测试报告 ZIP 和该包源码。

```sh
export DEVDESK_SDK="$PWD/sdk/domain"
host="$PWD/target/debug/devdesk-host"
out="$PWD/target/round2"
cargo test --locked -p devdesk-adapters --features test-fixtures --test configuration_changes
node --test tests/entrypoints/{service_client,service_transactions}.mjs
python3 scripts/check/runtime-suites.py execution S saga-manual --jobs 1
python3 tests/entrypoints/runtime_retention.py basic delegated --host "$host" --out "$out/retention-recheck"
python3 tests/entrypoints/service_ocr.py --case c5 --host "$host" --report "$REPORT_ZIP" --out "$out/dev-ocr"
export DEVDESK_BASE_HOST="$out/base-host"
export DEVDESK_LEGACY_HOST="$out/old/target/debug/devdesk-host"
for suite in states children; do
  python3 "tests/entrypoints/runtime_${suite}.py" upgraded --host "$host" --out "$out/$suite-upgraded"
done
for suite in R F U; do
  python3 tests/entrypoints/domain_runtime.py --suite "$suite" --topology machines --host "$host" --out "$out/release-$suite"
done
```

- A1 由平台提供身份、授权、版本、摘要与回执。业务判定留给行业包。A2 预检只报告能力，真实动作仍由原授权执行方提交。A3 新启动读取已保存配置，旧实例保留原绑定，主动切换需按新预演执行。实际外部模型与客户现场签署不在本轮验证范围。
- 首轮复验包含客户端 21 项、Host 24 项和双端清理防重。第二轮内核 140 项，配置 8 项，资源冲突 1 项，领域包 31 项，计划与诊断 11 项，运行配置采用及冻结 5 项，Host 定向 17 项。Node 30 项含上述 21 项。状态、配置、重放、迁移、争议套件通过。SDK 模板已刷新并校验摘要。类型生成、Web 类型与变更文件 ESLint、Rust 格式、架构边界、Web 边界、文档与本地链接检查通过。
- 最初的 OCR 合成问题缺少答复 Schema，修正后通过。配置审阅最初误包含生成时间，已改为稳定的候选和相关读取依据。旧重放夹具使用未声明操作，改为声明的读操作，未声明路径独立保留负例。
- 子请求 `within` 的 50 ms 领先和 S 的公平轮转在并发负载下曾出现顺序偏差，按原断言重跑通过。子请求的 `both`、`moved` 见 `again/children`，`within`、`offered` 见 `child-final`。S 的锁测试原来在共享连接池内排队，改用独立续租连接后实际触发 PostgreSQL 55P03。仍需在负载专项验证调度稳定性。
- 变更涉及的 Python 文件按相同 Ruff 规则对照，第一轮基线 21 条，本轮仍有 20 条既有提示，无新增。未跑全仓或正式生产验收。第四轮性能指标不从本轮耗时推导。第三轮需先按执行记录确认部署与验收对象。
