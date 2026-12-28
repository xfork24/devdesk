# 第一轮 · 恢复后不漏业务，撤销后不再启动新动作

**工作树已实施，定向验收通过** · [验收记录与未验证范围](RESULTS.md) · [总计划](../PLAN.md) · [发现明细](../FINDINGS.md) · [决策与记录](../EXECUTION.md) · [下一轮](../02-runtime-and-trust/PLAN.md)

本轮主责 14 条。目标是让一次提交从客户端到工作台可以连续追踪，对未知结果、撤销和清理后的重放给出确定行为。先修复已有反例，对条件性风险先构造判例。暂不重构工作流、提升吞吐或开放集群批量 feed。

## 1. 固化基线

- [x] 记录实际 SHA、SDK 与 Host 版本，按[评审依据](../BASELINE.md)把反例转为独立断言。优先在 [service_client.mjs](../../../../tests/entrypoints/service_client.mjs) 增加两条同页事件，消费首条后销毁迭代器，从对外 cursor 新建。保留旧客户端和旧 Host 组合。
- [x] 建立三套受控输入。事件含跨请求同序号、不可见项与历史压缩，列表含 301 条、过滤短页与多审批，通知端能阻塞第一条并记录每次真实发送起点。用可控时钟和同步点复现竞争。
- [x] 核对 [retention 现有断言](../../../../tests/entrypoints/runtime_retention.py)和开发 purge 的保留条件。原清理后可建单的约定已由 Q1 改为永久防重。历史缺口与升级要求见验收记录。

## 2. 依次实施与验收

| 工作项 | 修改入口和动作 | 必须观察到的结果 |
|---|---|---|
| 1A · C01、C03 | `services/feed.rs`、`sdk/service-client/index.mjs`、服务 Schema。分离逐项消费位置与页尾扫描位置，传递 `compacted_through`。旧服务只给页尾时，消费完一页才允许提交页尾 | 每条之后重启都能取到下一条。兼容重放可由请求 ID 与 seq 去重，空页能前进。断点早于保留范围时明确报告缺口与重建办法 |
| 1B · C04、C11 | `web/src/core/cluster/` 的请求、审批、实时刷新。保留续页位置，筛选变化重置，去重合并。读到的位置只覆盖已展示并验证过的页 | 浏览器连续加载越过 125 和 200，最终 ID 集合与后台完全一致。空页有后续时可继续。页间修改首项后停止产生事件，界面仍能自行收敛 |
| 1C · C05、C06、C08、C13 | 检查两端 SSE 终态、SDK 解析与取消、`DomainSandboxHost.tsx` 和 `sandbox-runtime.ts`。解析成功后才推进位置，干净断流也受重试预算约束，超额订阅明确反馈 | 终态游标立即释放槽位。坏帧不会被悄悄越过。重复打开、取消及换项目后连接、计时器和监听器回落。第五条订阅收到明确结果，释放后可重新申请 |
| 1D · C07、C12 | SDK 上传与通用 RPC 只由一层管理总重试次数。区分本地编码错误、明确拒绝、可重试失败、未知结果。核对协议版本、ID、结果或错误，保留事务专用规则 | 400 仅发一次，503 总次数不超过声明预算。空结果、错 ID、断流均不冒充成功。未知写操作不自动重发，先核对业务回执 |
| 1E · R04、D21 | `crates/host/src/services/webhooks.rs` 逐条核验发出资格，回写绑定领取身份与状态。撤销使旧领取失效，在线记录移除可用密钥，保留审计与恢复约束 | 领取 16 条后阻塞首条并撤销，其余不再发起。迟到成功、失败都不复活队列。先发出的请求记录真实结果。旧备份恢复后先核实撤销状态才允许投递 |
| 1F · R03 | 按 Q1 同步开发 purge、集群 retention、重提入口和部署指引。区分业务防重期与正文保存期，处理并发重提和不可追溯的旧键 | 覆盖清理前后、窗口两侧、同键异文、离线重放、双入口并发。须保护的键不生成第二单。不再提供过期后可复用的键，无法证明的历史记录不承诺已恢复 |
| 1G · C09 | 修正公开声明的模块路径和分发脚本，检查 SDK 模板与正式解包内容 | 空项目分别导入常规、事务入口，NodeNext 和 bundler 在开启声明检查时均通过。发布包声明的命令和依赖可用 |

## 3. 回归与交接

在仓库根目录准备 Web 依赖、测试 Host 与隔离数据集。下列为定向入口，另跑新增的真实浏览器、断连、撤销和解包消费者用例。`services/` 简写指 `crates/host/src/services/`。

```sh
export DEVDESK_SDK="$PWD/sdk/domain"
cargo test --locked -p devdesk-host --bin devdesk-host -- services::feed:: services::webhook_tests::
node --test tests/entrypoints/service_client.mjs
node sdk/service-client/generate-types.mjs --check
web/node_modules/.bin/tsc --noEmit --module nodenext --moduleResolution nodenext --target ES2022 --skipLibCheck false sdk/service-client/index.d.ts sdk/service-client/transactions.d.ts
python3 scripts/check/runtime-suites.py clients desk retention retention-ledger
./scripts/release/package.sh sdk-template
./scripts/release/package.sh sdk
```

- [x] 做一次连贯演练。提交含分块材料的请求，消费中断，工作台恢复并翻页完成审批，撤销通知，清理后按原键重提。以服务端记录、客户端已处理集合、通知接收端和实际业务单数交叉核对。
- [ ] 正式发布时先发可兼容旧协议的消费端，服务端新字段按版本协商。回退不得丢弃防重记录、复活已撤销投递或恢复失效密钥。无法识别新持久化格式的旧程序禁止写入。
- [x] **退出条件**为三类观察结果一致，重试和撤销判例通过，Q1 有正式决定及回归。把版本组合、失败样本、剩余限制和可复跑命令写入执行记录。第二轮复用这些断言校验双端状态。
