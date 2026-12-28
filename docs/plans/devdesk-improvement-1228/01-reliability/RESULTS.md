# 第一轮实施与定向验收 · 2026-12-28

[本轮计划](PLAN.md) · [总进度与决定](../EXECUTION.md) · [问题依据](../FINDINGS.md)

**结论　14 项均已实施并通过本轮定向验证。** 工作树分支 `codex/devdesk-improvement-1228-01`，起点 `c6e8f450d0e15e7a21cc6bffa5972dac5f48363b`。Host 与领域 SDK 为 0.6.0，服务客户端为 0.1.0。沿用仓库版本号，本轮未发布。初始评审和计划在 main 工作区尚未提交，已复制到工作树继续记录，主工作区的文件未改。

## 决定及验证结果

| 主责项 | 交付行为 | 实测依据 |
|---|---|---|
| C01、C03 | 开发 Host 通过请求头 `X-DevDesk-Feed-Version: 2` 协商逐条全局位置。旧页仅最后一条提交页尾，中途可重放。生产单条返回保持不变。清理缺口要求重读快照 | 同序号跨请求、不可见项、旧页和空压缩页均有判例。开发 Host 真实请求首条后断开，逐条重开，28 条序号连续。集群清理后验证早期游标拒绝与从新快照继续 |
| C04、C11 | 点击沿末游标追加，按请求或审批复合身份去重。筛选重建，自动刷新重读已展示的页，水位取共同覆盖的位置。详情不再推进列表水位 | Chromium 在实际工作台用真实响应样本构造 301 行，混入空页、交叠行、一单多审批和翻页时的首项变化。调用与审批分别读 19、22 页，逐行对齐。另用真实测试订单完成 3 次批准，覆盖丢回执、双标签重复确认与目标流水核对 |
| C05、C06、C08、C13 | 终态末游标返回 204。SSE 先解析再记位，无进展断流有重连上限。结束等待即移除监听器。iframe 超额订阅关闭并报告 busy | 真实开发 Host 连续 66 次末游标订阅均结束，另验 64 名额、429、撤权和断线重放。集群 B 复验末游标。SDK 坏帧、空流、取消通过。隔离 iframe 第五条关闭，释放后重订成功 |
| C07、C12 | 每块共用一次尝试预算，网络回执耗尽后只再查询一次已存位置。通用 RPC 核对协议、ID 和明确结果，未列为可重试的写操作只发一次 | 400 一次，503 在两次预算内停止。错误 ID、空结果、编码错误及未知写回执用例通过。集群 B 丢两次块回执，实际偏移为 0、0、1048576，提交返回同一文件 |
| R04、D21 | 发送前核对当前领取、租期与登记，回写只接受仍在发送的同一尝试。迟到结果单独审计。撤销移除在线密钥，恢复副本逐个核对活跃订阅 | SQLite 真实账本加受控发送器，领取 16 条、首条在途时撤销，只有首条发起。迟到 202 与 503 都不复活任务，旧尝试不能覆盖新领取。旧账本清密钥、恢复时遗漏空闲订阅拒绝准入、保留与撤销分支均通过 |
| R03 | 所有服务在原作用域及主体内永久防重。删除提交回执时在同一事务保留键摘要与布尔标记。保有原回执的请求继续沿用原返回规则 | 双 Control 并发提交同键只产生一个 ID。归档清理后两端重放均拒绝，同键异文拒绝，新键可建单。开发 Host 完成材料上传、审批、清理、重放和新单。清理事务回滚不提前占键 |
| C09 | 声明用带扩展名的相对引用。发行清单移除只适用于源码仓库的生成命令及脚本引用 | 修复前 NodeNext 有 4 个 TS2834。更新模板和正式 SDK 后，在独立空目录导入两个入口，NodeNext 与 ESNext/bundler 均在严格声明检查下通过。归档校验通过 |

### 验收口径

开发 Host 的连贯演练用真实服务 API 和 SDK 完成。先上传材料并提交，保存首条位置后中断。另一单进入等待，按每页一条找到原单。撤销原单的完成通知，由审核角色确认，重读至终态后清理，再分别用原输入与不同输入重提。集群工作台的浏览器审批和深分页单独验证。301 行是受控分页数据，真实测试订单与模拟银行另行对账。开发 Webhook 在途竞争用可控发送器验证，没有向公网发送客户资料。

最初新增的 4 个 SDK 反例在旧代码上均失败。浏览器测试首版模拟登录漏了 actor，第二版没有收尾用于采样的真实测试订单。补回身份字段及实际批准、核对与结案后，分页和丢回执两个场景均通过。此前失败未计入通过数。

A1 由 Host 或账本提供游标、修订、领取次数与恢复清单。A2 发送由已取得资格的投递器执行，恢复决定由操作员给出，客户端不代替目标判定未知结果。A3 本轮未改 Agent 运行配置或 Harness 选择。未运行全工作区、第三轮高可用与真实商户验收，也未启动暂停中的容量专项。

## 复跑入口

在独立工作树根目录使用仓库要求的 Node 24、Python 虚拟环境、Chromium 和 Docker。本次初轮部分检查使用本机 Node 26，客户端测试、正式包消费及开发 Host 最终演练复核使用 Node 24.13.0。令 `DEVDESK_SDK` 指向当前工作树并准备 Web 依赖和测试 Host。Rust 使用 `CARGO_PROFILE_DEV_DEBUG=0`、`CARGO_INCREMENTAL=0`。

- Host 定向测试 37 项通过，覆盖 `services::{feed,webhook_tests,purge,store,http,rest_tests}`。适配器 `cargo test --locked -p devdesk-adapters --features test-fixtures --lib schema_migration::online::` 4 项通过。
- `node --test tests/entrypoints/service_client.mjs tests/entrypoints/service_transactions.mjs` 21 项通过。生成类型检查、源码声明 NodeNext 编译、Web Core 构建、Web 类型检查和改动文件 ESLint 均通过。仓库 Rust 格式、架构、Web 边界和文档检查通过。
- `python3 scripts/check/runtime-suites.py retention retention-ledger clients desk` 四组通过。另跑 `B` 通过。强化并发断言后，重跑 `runtime_retention.py basic` 通过。各组使用相应改动完成后的工作树构建，未将整套集群测试在最后一次构建后全部再跑一遍。
- `tests/entrypoints/` 下运行 `runtime_parity.py reliability`、`runtime_desk.py pagination dropped` 和 `service_stream.py`。均传 `--host "$PWD/target/debug/devdesk-host" --out "$PWD/target/独立结果目录"`。最后一项需先构建 intake-service.zip。独立 iframe 测试用 `python3 tests/fixtures/intake/build.py target/web/intake-register.zip --ui` 与 `npm --prefix web run test:e2e -- domain-streams.spec.ts`。本机另指定了虚拟环境解释器及 Web 的 node_modules 路径。
- `./scripts/release/package.sh sdk-template` 与 `./scripts/release/package.sh sdk` 均通过。用 `runtime_package.py` 的 unpack 和 client 对本轮 SDK 单独验收。正式 SDK 归档 SHA-256 为 `1ed80653f01f788914c472ab5ae5ed86023de29ab9571cef064e571e883fd49d`。尚未构建整套发布版 Host。

## 升级与回退限制

1. 先更新消费端，确认旧页按请求 ID 和 seq 去重。旧客户端仍按页尾保存时无法获得逐项恢复保证。历史已漏读的事件须对账重建，新的游标无法倒推消费结果。
2. 清理前升级所有受理与清理节点。永久防重会按清理键数增加少量长期存储。无法补回旧版本已删除且无可追溯记录的键，恢复备份也要核对切点之后的业务流水。未知结果不得换键重发。
3. 开发服务账本升级为 v5，旧密钥迁移和未来版本拒写随本轮完成，提前覆盖第二轮 R08 的账本入口。旧程序曾接受高版本，无法由新程序约束旧二进制。禁止新旧程序混写，回退前停止受理、清理与通知，保留新防重和撤销记录。未经验证的旧版本不得恢复写入。
4. 外发以发送前最终资格检查为界，已进入发送的请求无法撤回。备份恢复的每个活跃订阅均需明确的 keep 或 revoke 与依据。详见[恢复流程](../../../design/data-and-recovery.md)和[生产保留策略](../../../runtime/storage-and-recovery.md)。未对用户存量数据执行迁移或回退。

后续按[第二轮计划](../02-runtime-and-trust/PLAN.md)核对实际合入基线，复用本轮断言和双端样本。第一轮没有尚待决定的产品选项。
