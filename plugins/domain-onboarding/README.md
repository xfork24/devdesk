# 领域接入

L2 领域服务负责业务定义、接入流程和交付条件。L3 接入工作台提供访谈、项目配置、审批和交付体验。版本 `0.5.0` 新增 `domain-onboarding.lifecycle` v1，使用同一编号持续跟踪建模与研发往返、签署、试装、发布和试点交接。详见[接入协议](../../docs/design/reference/domain-service-api.md#领域接入与交接)。原 L2 接入服务 `domain-onboarding.intake` 支持外部申请、范围核实和 H1 已签定义交付。自带和外部 L3 可共同接续。详细说明见[接入服务](../../docs/plugins/domain-onboarding.md#接入服务)。

用 `python3 build.py /absolute/path/domain-onboarding.zip` 构建接入包。独立构建设置 `DEVDESK_SDK` 为解压后的 SDK 路径，安装其 requirements.txt，使用 Node 24 和对应 Python 环境。

打开接入包后，可在左侧查看「基础组件」「角色与代理」「流程与规范」。从「领域接入」创建项目和事项。默认流程允许文字起步或添加多批混合材料，由分析师、架构师和独立评审协作产出供人确认的定义。如需工作簿试算、试装和上线，在「接入目标」选择「双表制表 · 试装与上线」。

- [包清单](domain.json) · [声明式目录](catalog/manifest.json) · [默认绑定](catalog/defaults.json) · [领域服务](services/)（每个服务一个目录，[共享库](shared/)由 SDK 构建时链接）
- [包内导航与配置](../../sdk/domain/lib/workbench.mjs) · [原始材料和分页清单](attachments.mjs)
- [业务分析师](ANALYSIS.md) · [接入主管](COORDINATION.md) · [软件委托](DELEGATION.md)
- [接入工作台](web.mjs) · [部署说明与阶段记录](../../docs/plugins/domain-onboarding.md)

选择「向已有领域包新增业务」，或从其他已激活包点击「新增业务」进入。分析师会核对既有业务、触发与交接条件，架构师增量合并完整定义，独立评审核对新旧反例。签署绑定原包摘要和公开来源。遇到目标变更须重新复核，研发交接仅限原软件项目。[配置来源和装配业务页面](../../docs/sdk/cli-and-packaging.md#已有领域包新增业务)。
