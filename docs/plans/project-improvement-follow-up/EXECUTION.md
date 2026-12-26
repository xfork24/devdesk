# 两个内置包的项目改进 · 执行记录

2026-12-26，UTC+8。[计划与判定条件](PLAN.md)。**隔离实施中，尚未通过。**

## 授权与隔离

- 本地分支 `codex/project-improvement-follow-up`，独立 worktree。远端 [RSI 隔离验收分支](https://github.com/xfork24/devdesk/tree/acceptance/rsi-follow-up-20261226) 从 `955e93f5a384c6055b2c479d5885566f9efc546c` 创建。仅允许受管修复经检查通过后合入该隔离分支。禁止改动 main、原 Host 或正式发布。
- 原 Host 4392 只读核对五项，未向原项目提交命令。验收使用独立 Host 4406、独立数据和 DevDesk 源码项目 `5b34b6e0-7660-43bc-bea1-128fbacf2347`。两个 Host 均通过 GitHub 连接查询核实为 xfork24。连接的仓库为 xfork24/devdesk，主线和分支命名空间均为 `acceptance/rsi-follow-up-20261226`。
- 使用第五轮相同的接入包 0.5.29 和研发包 0.6.101。源码项目使用 Feature 29、Engineering Standard 29、Rust 固定编排，8 个岗位均绑定 Pi 与 GLM 5.3 Flash。确认部署或复验时还需核对新的包、镜像和任务冻结回执。
- `review/` 和 `data/` 是未提交的现场资料。核查以项目内的请求、工作流、工具和运行回执为准。保留脱敏证据与草稿，禁止将原始数据库、会话或凭据纳入提交。

## 第一批 · 受理与阻塞

| 时间 | 已完成或阻塞 | 可核查依据 |
|---|---|---|
| 13:20 | 复核原项目 | 2 条平台事项可取得转交材料，3 条岗位事项均不能生成经验。原数据目录注册的是绝对路径，直接复制 Core 后项目不可用，停止该副本，改用隔离 Core 发现复制的项目 |
| 13:21 | 接入项目可读，原研发项目副本接入失败 | 读取接入事项 `211fb7a…` 的转交对象与原件相同。原研发副本 `89cd1d0a…` 返回 `incompatible_dataset`，本地仓库路径与复制位置不符。未修改原库或伪造项目路径 |
| 13:22 | 基线预检首次失败 | `4772d107-7e63-495f-5065-da487a0e2a08`。断网容器缺少 openpyxl，另有凭据清理时间判断失败。保留环境错误，未记通过 |
| 13:25 | 隔离源码项目第二版配置通过专项预检 | `c8cd14db-ebea-875c-3a9e-a3a51f9de7c5`。排除上述两个测试模块后，受管容器 142/142。本机独立运行 tests/live 全部单测 150/150。两种环境分别记账，未据此认定受管全量或 Rust 回归通过 |
| 13:25 | 接入项目副本写入受阻 | 保存 repair_project 返回 storage / immutable configuration，后台 catalog 同样报错。未变更数据库约束。必须补齐来源项目与接收项目之间的交接 |
| 13:25 | 源码项目受理第一单 | 将接入项目返回的原样脱敏材料提交到工作台同一接收 RPC。接收策略 finding-repairs 第 1 版，摘要 `cd31d59f6c48044b6d925cc871bf552bdc43255c09108f660cb33dced6130ddb`，请求 `workflow_improvement_request:23a1ef5852d258586433265593467a4d9073b56b7d2ae9c3fd471cadeea4fd14`，提案执行 `c57c1a2e-ef9c-be1a-d4bb-eb8966e1d28b`。来源关联尚未写回，禁止重发立项 |
| 13:26 | 请求产品内分析阻塞 | DevDesk Manager 项目会话 `334a9628-4d97-809d-39fa-190141896691`，首轮 `e1cabae7-d397-1e95-0ff4-4a47d2150456`。已设独立的 discussion 来源策略 rsi-path-repairs |
| 13:28 | ① 内部登记成功 | 提案生成 Feature `01e7b617-6d76-527b-b81d-e0b6740bcc5d`，正式交付实例 `dafb9353-38d8-6faf-6c2c-3fc3e93abf2e`。第一版需求 `6ad076dd-fd57-2b94-594a-5c3b8dde535e` 仍有放宽签署门禁的选项，需要内部返工 |
| 13:29 | ③ 内部受理成功 | 研发项目原样脱敏材料摘要 `8261ca65b03b7b43dcea04f29690c46f23134da285677ea98bba700b7d645cf7`，请求 `workflow_improvement_request:08eef0292e34cbf99e18e951cb9c239367ff9e3a6beeade2ae3c15970e1e1a01`，提案执行 `242ddb74-a205-bccd-083b-9e8f54f3a11e`。同样未写回关联 |
| 13:33 | ③ 提案超时恢复 | 首轮 `8387b4d…` 超过 240 秒。核实只读提案轮已取消、没有输出和登记副作用后，在同一提案执行内重试 |
| 13:34 | 受理 RSI 路径阻塞 | Manager 首轮完成。本项目经验核验通过，以 conversation.send 提交项目讨论反馈。请求 `workflow_improvement_request:ac046a8117ec75e81e056afa86c045887436a6dc5981630ba0345f29fcdf299d`，提案执行 `b4fba99e-8688-4324-bad5-f769cac1d206`。范围包括不可变配置冲突、仓库路径变化、交接续办和归档经验读取 |
