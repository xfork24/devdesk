# 领域包

领域包承载 L2 领域服务，可附带自有 L3 领域前端。外部网站也可独立提供 L3。[分层与实现边界](../docs/design/domain-platform.md) · [领域服务](../docs/design/domain-services.md)

本目录的两个包都声明了工程扩展，只在开发 Host 运行。能部署到生产集群的条件见[运行时手册](../docs/runtime/README.md#哪些包能在生产运行)。

| 目录 | 发布方式 | 内容 |
|---|---|---|
| [software-development/](software-development/README.md) | 独立领域 ZIP | Feature/Task 工作流、角色与 Agent、Skill、Spec、Delivery、Standard、工程工具、运行处理器和 Web 贡献 |
| [domain-onboarding/](domain-onboarding/README.md) | 独立领域 ZIP | 业务定义、分析、委托、验收、上线与接入工作台 |
| [打桩日报](../scripts/release/domains.json) | 独立仓库目录（`path` 配置） | 异步识别、生成、复核、审批与报告交付 |

每份目录通过 manifest 明确列出发布范围。已发布源按 `identity:revision` 引用。软件开发包的源使用 `software-development.` 命名空间，直接维护当前修订，并可引用已发布的[内核能力](../kernel/README.md)。

```bash
./scripts/check/check-defaults.sh
./scripts/check/check-permissions.sh
```

前者核对文件归属和引用，后者检查权限 Schema。[内核目录](../kernel/README.md)的改动随 Host 构建，领域改动随新版本 ZIP 发布。工作台运行时以已安装的目录及执行冻结快照为准。内置插件详解见[内置领域插件文档](../docs/plugins/README.md)，开发领域包见[领域开发 SDK](../docs/sdk/README.md)和[领域插件上手指南](../docs/onboard/README.md)。
