# Agent Teams 执行与验收台账

2026-12-12 用户批准按[总计划](PLAN.md)执行 R13 范围。集成分支 `codex/teams-integration`，基线 `d102b68a6552ebb92c2911f07fd10d551d4e8213`。原现场只有本计划和计划索引未提交。旧 P5c 保持暂停。开发分支完成独立初验后才进入集成队列，合并后另行验收。

## B0 基线

- macOS arm64，8 逻辑核、16 GiB 内存。开始时磁盘空余 73 GiB。Cargo 1.99.1、Node 24.13.0、Python 3.12.14、Docker Server 29.10.1。开发阶段每个 Rust 构建最多先用 2 个作业，各工作区独立 target 与数据目录。最多保留四个活动开发 worktree，小改动串行换分支复用。
- 开工前已复算 193,519 行实现。精简比例仅作参考。固定测试分母 D01–D18、V01–V22、T01–T22，联合门禁及故障定义沿用各子计划。禁止复用旧试点的审批或以模拟结果代替真实验收。
- `python3 -B tests/entrypoints/rpc_contract_inventory.py` 在基线拒绝 `skill.rs` 和 `workflow.improvement.run`。Git 树为 2,771 个文件、48,842,071 字节。文档检查通过。先复现本项反例再修复。
- 开工前 dist 已有制品仅作辨识，不能作为本批次候选。SHA-256 分别为 Host `56a45478a1ae97d99db458bcbc92061539dbfa6adf738c73c5ed2f34ead61b2b`，Web `9a17e196719ff1cf5860ac7f8b7fc2b9752951a1342da25c68c686b4617b635f`，SDK `eb0b827ce7fa92a62e3951a9d06cd95cb4f689617adfabae9426b2c5f419feac`，软件包 0.6.47 `6466239058c181623eb29a30d3803b513f25ea8ced0429163394bdf1be2dda10`。
- 集成负责人按工作项分配独立复核，生产模型、真实签署、已授权隔离远端及外部样本须在对应验证前核实。未就绪的项目保持待验，后续真实用户与双机资源按 R46 确认。独立样本与原件保存在受控目录，代码仓库只保留索引。

## 首批调度

| 工作项 | 本地分支 | 初验 | 进度 |
|---|---|---|---|
| 1A | `codex/teams-1a` | D01、D02、D16 | 开工 |
| 1G | `codex/teams-1g` | D13 | 开工 |
| 1H | `codex/teams-1h` | D14 | 开工 |
| 2A | `codex/teams-2a` | V01、V14 | 开工 |

1I、1B、1C、1J 已达到依赖条件。其他任务按总计划表释放。G1、G2、G3、J13 均待验。
