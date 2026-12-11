# 发布与合入门禁验收

验收日期 2026-12-11。基线为 main 的 8b16f5045202d88507c42fe9ee9406ca81fa4cfd。实现与本地验收在 codex/release-integrity worktree 执行。操作步骤见 [发布与合入门禁](../../../design/release-integrity.md)。

## 入口合同和门禁

- RPC 清单通过，包含 289 个内核合同、23 个工程合同、13 条 HTTP 路由和 59 个非方法字面量。runtime.controller.finalize_replaced 延续基线中的内部分类，公共 HTTP 生命周期合同增加能力清单缺席和 JSON-RPC -32601 断言。
- 实际 Host 的生命周期入口合同通过了公共 RPC 断言、并发初始化和重启核对。事件尾流、模板重置与数据集协议合同也通过。
- 运行准备合同复验通过，临时将 HTTP 客户端等待预算提高到 120 秒并保持 Host 断言。复验覆盖显式 CLI 回退、开发 .env、克隆中断、保留工作副本及重试。提取后的 macOS Host 通过原始超时下的全套独立 HTTP 合同及系统代码签名核对。独立 Host 冒烟核对了真实领域安装、激活、新建项目和退出。
- Rust 格式与全 workspace Clippy 通过。无默认特性的 Host Clippy 通过，纯内核 Host 测试通过 63 项，2 项标为 ignored。
- Rust 全 workspace 回归执行完毕，原始运行有 926 项通过、41 项 ignored、2 项失败。工程工作流组 127 项全部通过。GraphQL 诊断失败来自修复前编译的测试程序，最终代码重编后工程适配器 25 项全部通过。管理器读取测试在并行执行时两次触发原有的 10 秒门槛，两次单测复跑及管理器组的 12 项串行复跑均在原时间限制下通过。全量命令的原始退出码为 101。
- 文档与架构守卫、默认目录及权限守卫通过。当前项目库表更新为 v65，来源见 project/schema.sql。核心的 94 个配置源、48 个工具及 13 条路由均有源码派生检查。计划索引三处链接已修复。
- 通过 GitHub 公开 API 检查 xfork24/devdesk 的 main。该分支的 protected 为 false，requirement contexts 为空，rules/branches/main 返回空数组。查询到的原 CI 矩阵为 Ubuntu 和 macOS 两个 Job。
- 新工作流的 Rust 矩阵汇总、Web 和依赖审计都覆盖 PR、合并队列候选和 main 推送。所有仓库工作流的外部 Action 引用固定到经上游标签核对的完整 SHA。actionlint v1.7.11 通过。

## 构建、签名及来源证明

- Web 的 Lint、类型、格式、边界和生产构建通过。Web Core 和 SDK 的两次打包分别逐字节一致。两个领域均在只包含 SDK 制品与各自源码目录的环境中完成 npm ci、Lint、类型检查和 ZIP 构建。两份独立 ZIP 分别与完整检出的发布 ZIP 逐字节一致。
- macOS Host 两次重新编译并打包，原始归档 SHA-256 见下表。两份嵌入式签名分别通过系统验证。移除临时副本的签名并规范化归档元数据后，成员内容摘要一致，为 52dcebe288c8b4198ec542861358b45bdc8097c1bac399bbae43d20a06af7af1。两次签名内嵌的签署时间不同。
- 正式归档浏览器验收通过。浏览器校验五份制品、SDK 能力清单、独立安装跨境出海包、运行期激活和回退、100 次并发目录查询、SIGKILL 后恢复、已有项目和关联 worktree 恢复、以及多 Host 的项目独占写入。浏览器核对了领域 iframe 无同源权限、领域页面无法写入数据目录及受信任 RPC 保存后恢复项目。
- 使用提取后的 macOS Host、Web Core 与软件开发 ZIP 复跑原始双客户端合同，退出码为 0。两个浏览器和 Python 客户端共用领域数据，覆盖真实 Docker worker、跨客户端项目移除与重开、热加载与卸载。先前尝试在浏览器等待或卸载阶段超时。
- Node 入口合同 45 项全通过。依赖审计通过，Rust 和 Python 无阻断公告，两个领域锁无 npm 公告，Web Core 有 7 项中危报告。RustSec 另报告 chrono 和 unsafe-libyaml 两项维护状态。当前例外清单为空。夹具确认精确版本可匹配、到期例外会使审计失败、缺失高危公告明细的结果也会被拒绝。
- 使用测试公钥和私钥签署了两个现有 ZIP 夹具，SDK 验证通过。另用本轮构建的两个正式格式 ZIP 在独立数据集上验证 Host 安装与激活。作用域内的正确签名被接受，未知密钥和篡改正文被拒绝，两个领域的 Web 目标均为 iframe。Rust 通过 RFC 8032 三个标准向量和篡改检查。Node SDK 跨运行时夹具通过正确签名、轮换并行期、旧密钥撤销和重启停用检查。外部 L1 原有签名格式的注册和恢复夹具通过。归档比较夹具确认修改时间及属主会改变完整归档字节而保留成员摘要，改单个成员正文会被拒绝。发布记录夹具独立核对六个归档文件与其最终 SHA-256。
- 正式 GitHub OIDC、签名环境、发行标签和最终 Release 界面需要发布管理员启用并实跑。夹具的密钥、归档和记录仅用于本地证明合同。

| 本地复建产物 | 原始归档 SHA-256 |
|---|---|
| devdesk-core-host-0.6.0-aarch64-apple-darwin.tar.gz，第 1 次 | ca4556ea4d29d38a90e0d388cdfeacdc60ea74390fea5f79f270b0d9f76e553f |
| devdesk-core-host-0.6.0-aarch64-apple-darwin.tar.gz，第 2 次 | 376ea5048c30dffb25ccc515bcec9ce0d02c67e62beee0af2512b9cf6b25b7d5 |
| devdesk-core-web-0.6.0.tar.gz | d0ed191552e071b0823bdc02556e2a343cbc73c5db4dc36edf55426d05a4f806 |
| devdesk-domain-sdk-0.6.0.tar.gz | 9fe863ce3a4ef4b88e8646314d9dd66bec138a9f965702d26610c4de960dd1b1 |
| software-development-0.6.50.zip | c4de5ead644300a9fee55026fd6d8b46c20840ffc8dc7fb8b2753acadab1ece0 |
| ecommerce-outbound-0.1.20.zip | 591193f959f301cc6f2064a70bc9e540e654a2765191d59e5972606b4161894a |

## 工程发布身份和远端验收

- 针对最终代码，使用 Cargo 锁定的同一组依赖重新编译工程适配器，25 项单元测试通过，其中 22 项为 GitHub 夹具。覆盖旧 PR 编码、首次创建、丢回执后核对、缺少检查或审批规则、身份与旁路检查、远端拒绝、候选变化及已合入回执再读。可披露的 GraphQL 错误类型与原因保留在故障证据中。
- 代码按 GitHub 账号 ID、凭据来源和修订、确切分支、生效规则及空旁路名单核对。局部回执保存 GitHub 返回的 PR 作者和合入者。受保护的合入必须依赖 GitHub 原有门禁和 DevDesk 冻结候选。
- 专用仓库 xfork24/devdesk-integration-test 的公开 API 返回 404，现有 SSH 身份也返回 Repository not found。本机 gh 未登录，GitHub 插件未连接。没有可用的专用无旁路写账号及核验规则配置。
- 首次本地验收时，真实 PR 的失败门禁、审核后合入、候选变化和重启回执均待实跑。随后按用户指定的仓库开始远端验收。

### 后续远端验收

- 按用户指定改用公开测试仓库 xfork24/devdesk-project-2。只在 codex/release-integrity-acceptance 分支启用 ruleset 29255051，认证读取确认旁路名单为空。三个必过检查均绑定 GitHub Actions 应用 15368，并要求严格的目标分支更新核对及一次独立审批。测试仓库 main 保持原始 SHA b6042d241cb1a6f7e4fcc078f6992129e89bad89。 [生效规则集](https://api.github.com/repos/xfork24/devdesk-project-2/rulesets/29255051)
- 在 PR #4 使用真实 GitHub Actions 验证。修正测试夹具的浅克隆后，红色候选 259c10e 的 Required Rust matrix 失败，其余两项检查通过。用原候选 SHA 调用 Merge API 得到 405，响应包含失败检查。绿色候选 d86c83b 的三项均通过，用旧 SHA 请求合入得到 409，用新 SHA 请求得到 405，原因是缺少独立审批。两份测试合并提交分别为 6751094788d2ccaf5fa5f8110059521092cad6df 和 309db3ae66d5c5c8334fba88dfea3e0549f3a1c8，父提交都核对到了同一目标和各自的源提交。 [测试 PR](https://github.com/xfork24/devdesk-project-2/pull/4) [失败检查](https://github.com/xfork24/devdesk-project-2/actions/runs/48712787931) [通过检查](https://github.com/xfork24/devdesk-project-2/actions/runs/48712921198)
- 当前唯一有写权限的账号 xfork24 是仓库管理员，也是 PR #4 的作者。剩余的 DevDesk 无旁路发布、独立审批后的实际合并及重启回执核对，需要另一位非管理员发布者发起 PR，并由独立账号审批。
- 测试仓库的隔离标签 devdesk-release-integrity-acceptance-20261211 触发了真实 GitHub OIDC 来源证明。下载后分别验证了归档和发布记录的签署工作流、标签及源码 SHA bbfe81486e25d3071b2ca604d07a86831d51d16e。夹具归档的 SHA-256 为 9d13b6d07996ad956a1e182f4d129ec77459a350a944e57504277726413f8432，篡改后验签失败。该运行只上传 Actions 试跑产物。正式发布须在 xfork24/devdesk 合入实现并批准版本标签，经 official-release 环境审批并使用批准的 Ed25519 密钥。 [标签试跑](https://github.com/xfork24/devdesk-project-2/actions/runs/48713188336)
