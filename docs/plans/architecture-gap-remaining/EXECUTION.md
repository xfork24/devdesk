# W1–W4 遗留工作执行记录

按 [联合执行清单](../joint-execution/PLAN.md) 逐项执行。每项写：做了什么、验证、没验证什么。

## P0 准备

| 项 | 结果 |
|---|---|
| P0-1 `scripts/check/check-gap.sh` | 新增，`--fast/--mid/--full`。快速门（fmt、clippy、架构、文档、RPC 清单、Node reducer）依赖已编译时约 18 秒，冷编译约 1–2 分钟。文档检查只容忍既有的 3 条失效链接 |
| P0-2 A1 起点失败的 Node 用例 | **产品回归，不是测试过期。** 新签的 H1 取代旧定义时，`domain-onboarding` 的 reducer 在“尚未授权”分支直接发出新授权稿，没有先停掉按旧定义发出的委托，旧授权可能活到新授权批下来之前。修复：新定义（`proof` 不同）出现且有在途票据时，先 `cancel_call`，停稳后再走授权。`service_lifecycle_reducer.mjs` 11 项全过 |
| P0-3 A2 W1-10 余项 | 结论：`repository_effect_` 前缀、`git-operations` 目录、`project_migration` 的 `repository` 目录是已落盘的名字，**不改**。原因：改名要迁移已有数据，而项目基线按规则“旧库拒绝、不迁移” |
| P0-4 脚本迁出计划目录 | `domain-onboarding-orchestration/e2e-run/` 里的脚本、JSON、输入图、证据文件迁到 `tests/e2e/pile_driving/`；计划目录只留 Markdown。日志放本机 `target/e2e-archive/`（未入库） |
| P0-5 执行记录 | 本文件；`architecture-gap-acceptance/EXECUTION.md` 在 P5 创建；领域接入的记录写进 `domain-onboarding-orchestration/EXECUTION.md` |

未验证：全量 `cargo test`（按约定每阶段最多跑一次，放在阶段末）。
