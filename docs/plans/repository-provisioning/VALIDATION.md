# 仓库准备与主管说明验证

## 实现

- L1 `engineering.git/1` 登记 `github.repository.prepare`，发布 `engineering-tool-repository-prepare:1`。`crates/engineering` 解析冻结输入与校验回执；`crates/engineering-adapters` 执行 GitHub I/O，并持久化意图、创建响应与回执。L2 未实现建仓逻辑，未向角色传递凭据。
- 接入需求表单记录新建或复用、owner/repository 与可见性。新流程 `onboarding:4` 的工程岗位首先准备仓库，再把真实分支和提交交给设计步骤。默认使用 Standard 10。工程岗位的 23 种模型与 Harness 组合均有新工具；旧源修订保留。
- 接入工程师 Skill 3、接入主管 Skill 5、软件团队主管 Skill 9 及其 Agent/Capability 后继绑定一起发布。说明须写明当前情况、具体缺失、用户动作或选项、下一步；内部字段放入技术详情。
- 历史补件读取按事项类型身份关联原服务，消除读取页面对完整修订号相等的依赖。历史执行与配置保持冻结。
- 保留旧配置闭包后接入包有 527 个 ZIP 条目。Host 与 Schema 的条目上限同步改为 1024，压缩 2 MiB、展开 8 MiB 的限制保留。

## 已完成检查

| 验证 | 结果 |
| --- | --- |
| 工程扩展单元测试 | 14 passed；含请求绑定、拒绝工具参数覆盖及回执身份检查 |
| 工程适配器单元测试 | 39 passed；含创建、复用、同名拒绝、回执重放、未知结果不重发、明确拒绝的核对，以及建仓前网络失败的未写入证明和安全重试 |
| 接入与主管服务 reducer | 12 passed；新建与复用选择均随原申请进入事项 |
| 正式 Host / 两包 intake 服务 | 两包均完成真实受理、配置核对与取消；未调用真实模型 |
| 接入包隔离安装与启动 | passed；检查工程岗位工具绑定与原始申请输入，正式 Host 已启动接入事项 |
| 接入工作台浏览器回归 | 7 passed；含新表单、窄屏、旧规范、显式配置、历史补件和会话查阅 |
| ZIP 条目边界 | 600 个小文件可安装，超出 1024 个条目拒绝 |
| Host / SPI 原生测试 | 195 passed，9 项依赖真实环境的测试按默认忽略 |
| 工程资源与项目测试配置 | 23 passed，3 项依赖真实环境的测试按默认忽略 |
| 扩展工具目录隔离 | 新工具只注入声明对应扩展组的领域包，重新打开目录后仍一致 |
| 包构建 | domain-onboarding 0.5.3、software-development 0.6.72 均成功 |
| 静态检查 | Rustfmt、workspace/all-targets Clippy -D warnings、Web 类型/ESLint/Prettier、层次边界、目录闭包、引用索引、文档均通过 |

本地日志使用 `/tmp/devdesk-repository-*.log`，制品在本 worktree 的 `target/web/`。Docker 隔离验证显式使用当前 Desktop 的 socket；未改系统 Docker 配置。

## 现场与发布边界

远端原有 Rustfmt、Prettier 失败的修复已作为 `5f8b1258` 推送 main，Web 已回绿。新实现随后单独提交。全量 Rust 批次在应用更新时中断：此前已完成 955 passed、39 ignored；配置工作流套件中发现 4 条测试混用了源码默认 Agent 与冻结测试包。已改为从实际加载的包读取默认 Agent，4 条用例复测通过；该套件未完成的 12 条用例也全部通过。原批次中其余 136 条配置工作流用例通过、2 条默认忽略。Host/SPI 及剩余工程测试另行完成，未将中断批次记为一次完整 workspace 命令通过。

真实 GitHub 建仓语义由提供方夹具验证，未额外创建真实 GitHub 仓库。主管 Skill 已更新，未把模型提示改进冒充为一次真实主管对话验收。

4317 的既有 Host 与活动实例未被本 worktree 覆盖或重启。已有现场项目及其原接入授权继续保留；启用本轮 L1 工具需要采用相应新 Host 与领域包。

## main 合并验证（2026-12-17）

main 原有未提交的 30 个文件已保存为 `deaafb5e`，随后以 `f9c5606d` 合并远端建仓实现。将 main 新增的审批阻断核查与返工方法同步到默认主管 Skill 5，保留建仓与面向用户说明的新增方法，并统一格式。

合并后验证：Core 100 passed / 1 ignored，Host 187 passed / 9 ignored；接入与软件审批浏览器 9 passed；接入包正式 Host 隔离安装与启动通过。两包及 Web 构建、Rustfmt、Clippy all-targets、两套 Web 类型检查与 lint、架构、目录闭包、引用索引和文档检查均通过。日志在 `/tmp/devdesk-main-merge-*.log`。
