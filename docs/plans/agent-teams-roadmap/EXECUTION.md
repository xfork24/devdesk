# Agent Teams 执行与验收台账

2026-12-12 用户批准按[总计划](PLAN.md)执行 R13 范围。集成分支 `codex/teams-integration`，基线 `d102b68a6552ebb92c2911f07fd10d551d4e8213`。原现场只有本计划和计划索引未提交。旧 P5c 保持暂停。开发分支完成独立初验后才进入集成队列，合并后另行验收。

## B0 基线

- macOS arm64，8 逻辑核、16 GiB 内存。开始时磁盘空余 73 GiB。Cargo 1.99.1、Node 24.13.0、Python 3.12.14、Docker Server 29.10.1。开发阶段每个 Rust 构建最多先用 2 个作业，各工作区独立 target 与数据目录。最多保留四个活动开发 worktree，小改动串行换分支复用。
- 开工前已复算 193,519 行实现。精简比例仅作参考。固定测试分母 D01–D18、V01–V22、T01–T22，联合门禁及故障定义沿用各子计划。禁止复用旧试点的审批或以模拟结果代替真实验收。
- `python3 -B tests/entrypoints/rpc_contract_inventory.py` 在基线拒绝 `skill.rs` 和 `workflow.improvement.run`。Git 树为 2,771 个文件、48,842,071 字节。文档检查通过。先复现本项反例再修复。
- 开工前 dist 已有制品仅作辨识，不能作为本批次候选。SHA-256 分别为 Host `56a45478a1ae97d99db458bcbc92061539dbfa6adf738c73c5ed2f34ead61b2b`，Web `9a17e196719ff1cf5860ac7f8b7fc2b9752951a1342da25c68c686b4617b635f`，SDK `eb0b827ce7fa92a62e3951a9d06cd95cb4f689617adfabae9426b2c5f419feac`，软件包 0.6.47 `6466239058c181623eb29a30d3803b513f25ea8ced0429163394bdf1be2dda10`。
- 集成负责人按工作项分配独立复核，生产模型、真实签署、已授权隔离远端及外部样本须在对应验证前核实。未就绪的项目保持待验，后续真实用户与双机资源按 R46 确认。独立样本与原件保存在受控目录，代码仓库只保留索引。

## 2026-12-12 执行授权与合并节奏

- 每批在独立工作区完成自测，另由复核者验证。集成分支确认依赖、冲突及受影响场景后快进本地 `main`，在 `main` 复验同一提交，通过后正常推送并核对 `origin/main`。远端推进时重新集成验收，禁止强推。故障登记到对应工作项，不阻塞独立任务。
- 真实交付仅在 `xfork24/devdesk` 的 `codex/teams-live-*` 专用分支间创建和合入测试 PR。禁止把测试 PR 合入 `main`。可用现有 Codex 订阅与已配置的项目模型额度，不充值，额度不足时记录。
- 用户授权本轮由 Codex 代为审批和授权。逐项核对当前待审产物、调用者和影响范围，明确记录代理关系。独立真人签署另行计证。无需迁移旧测试记录，使用新隔离数据集。

## 首批调度

| 工作项 | 本地分支 | 初验 | 进度 |
|---|---|---|---|
| 1A | `codex/teams-1a` | D01、D02、D16 | 独立通过 `4dce3160`，集成 `5a066189` |
| 1G | `codex/teams-1g` | D13 | `8925b466` 自测后交叉复核，核对真实授权和撤权 |
| 1H | `codex/teams-1h` | D14 | `5d47f3ff` 已有真实订阅计数。单次订阅没有账单，回放测试费率不能代替正式价格。待复核 |
| 2A | `codex/teams-2a` | V01、V14 | `151e871c` 自测，待复核，保持隔离 |
| 1J | `codex/teams-1j` | D17、D18 | 独立通过 `fcdf9aa9`，集成 `9a5bc46f` |
| 1B | `codex/teams-1b` | D03、D04、D12 导出 | 复用 1G 工作区，已重现全树导出上限 |
| 1I | `codex/teams-1i` | D15 | 复用 1H 工作区，检查限制与实际角色绑定 |
| 1C | `codex/teams-1c` | D06、D12 查询 | 复用 1A 工作区，验证分页与读取边界 |

1F 按 1A 与 1J 的初验记录释放。其他任务按总计划表释放。G1、G2、G3、J13 均待验。

## 批次记录

1. `8c314602` 计划与 B0 登记在本地 `main` 复验后推送。27 项和四道验收关口组成无环图，8 个起点与 62 个独立场景编号复核一致。远端 Rust 两平台均停在已复现的 RPC 清单基线失败，待 1A 修复验证。
2. 1A 复核者为 2A 实施者。初验发现全局忽略内部指纹会漏报同名入口，收窄到哈希调用位置，复验六次注入通过。重建签名 Host 0.6.0 的默认与纯内核两种装配，各配 SDK 0.6.0。内置流程均得到待确认回执。软件包 0.6.54 在默认装配激活，纯内核拒绝 `handler_unsupported`。破坏 `host_version` 或 `domain_protocol` 均定位到字段。工作流正反例覆盖两端，删除废弃的 `delivery_policy`。本地签名调试构建的验证范围不包括全平台正式发行。

复验入口为 `tests/entrypoints/rpc_contract_inventory.py`、`test_architecture_checker.py`、`cargo test --locked -p devdesk-spi --lib`、`cargo test --locked -p devdesk-adapters --features test-fixtures --test schema_contracts`、`node --test tests/entrypoints/domain_sdk.mjs tests/entrypoints/domain_worker.mjs`，以及 [.github/workflows/rust.yml](../../../.github/workflows/rust.yml) 的双 Host 检查。隔离工作区保留 `target/cross-1a.iTBsrQ`、`target/{pure,default}-merged.json`。集成复核使用同批独立打包的 SDK 和软件包与新建 Host 比较。

3. `94eab2bb` 已在本地 `main` 重跑并推送核对。12 个架构反例、7 个 SPI、24 个 Schema、20 个 SDK 与 Worker 测试均通过，双装配、自检和 440 个软件源检查通过。远端 CI 分开追踪。
4. 1J 复核者为 1H 实施者。`python3 -B scripts/quality/implementation_size.py HEAD` 与独立导出复算 502 文件 193,519 行。两个构建入口各减 53 行，共用实现新增 58 行，独立试点净减 48 行。新文件路径、重复路径、分支去重、漏计和移出产品目录注入经修正后通过。拒绝原因、签署、重复副作用与恢复差异均被检出。`--behavior` 对照两种 CLI 快照，前后再恢复原版，均一致。两份生成源码逐字节比较相等，核心 SHA-256 `a0624c1498a73d1201b7471526837e59102a78a6d0df722e1c9d22208c0b759e`，工程 `a2c744d2573b52d388dac2a35fc8e343281daa02ef0d247c0d56c7ff97ec925c`。未分类的新语言和路径继续人工复核。

集成 `9a5bc46f` 计入 1A 的 17 行新增后为 193,488 行。运行 `test_implementation_size.py`、文档、架构、默认配置与 RPC 检查，重建签名 Host 并运行 `lifecycle_contract.py`，100 次并发设置恰有 1 次成功、99 次预期冲突，旧实例拒绝、断连恢复通过。配置目录 5 过 1 忽略、Schema 24 过、编排重试和恢复 13 过。隔离留样在 `review/teams/`。阶段级覆盖与独占性能窗口仍归 G1。
