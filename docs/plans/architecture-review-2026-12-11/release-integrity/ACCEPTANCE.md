# 发布与合入门禁验收

验收日期 2026-12-11。基线为 main 的 8b16f5045202d88507c42fe9ee9406ca81fa4cfd。实现与本地验收在 codex/release-integrity worktree 执行。操作步骤见 [发布与合入门禁](../../../design/release-integrity.md)。

## 入口合同和门禁

- RPC 清单通过，包含 289 个内核合同、23 个工程合同、13 条 HTTP 路由和 59 个非方法字面量。runtime.controller.finalize_replaced 延续基线中的内部分类，公共 HTTP 生命周期合同增加能力清单缺席和 JSON-RPC -32601 断言。
- 文档与架构守卫、默认目录及权限守卫通过。当前项目库表更新为 v65，来源见 project/schema.sql。核心的 94 个配置源、48 个工具及 13 条路由均有源码派生检查。计划索引三处链接已修复。
- 通过 GitHub 公开 API 检查 xfork24/devdesk 的 main。该分支的 protected 为 false，requirement contexts 为空，rules/branches/main 返回空数组。查询到的原 CI 矩阵为 Ubuntu 和 macOS 两个 Job。
- 新工作流的 Rust 矩阵汇总、Web 和依赖审计都覆盖 PR、合并队列候选和 main 推送。所有仓库工作流的外部 Action 引用固定到经上游标签核对的完整 SHA。actionlint v1.7.11 通过。

## 构建、签名及来源证明

- Node 入口合同 45 项全通过。依赖审计通过，Rust 和 Python 无阻断公告，两个领域锁无 npm 公告，Web Core 有 7 项中危报告。RustSec 另报告 chrono 和 unsafe-libyaml 两项维护状态。当前例外清单为空，过期例外会导致审计失败。
- 使用测试公钥和私钥签署了两个现有 ZIP 夹具，SDK 验证通过。归档比较夹具确认修改时间及属主会改变完整归档字节而保留成员摘要，改单个成员正文会被拒绝。发布记录夹具独立核对六个归档文件与其最终 SHA-256。
- 正式 GitHub OIDC、签名环境、发行标签和最终 Release 界面需要发布管理员启用并实跑。夹具的密钥、归档和记录仅用于本地证明合同。

## 工程发布身份和远端验收

- 代码按 GitHub 账号 ID、凭据来源和修订、确切分支、生效规则及空旁路名单核对。局部回执保存 GitHub 返回的 PR 作者和合入者。受保护的合入必须依赖 GitHub 原有门禁和 DevDesk 冻结候选。
- 专用仓库 xfork24/devdesk-integration-test 的公开 API 返回 404，现有 SSH 身份也返回 Repository not found。本机 gh 未登录，GitHub 插件未连接。没有可用的专用无旁路写账号及核验规则配置。
- 真实 PR 的失败门禁、审核后合入、候选变化和重启回执需要在管理员启用规则且提供可访问的隔离仓库后完成。远端验收状态为待启用。
