# 领域接入

L2 领域服务负责业务定义、接入流程和交付条件，L3 接入工作台提供访谈、项目配置、审批和交付体验。服务 `domain-onboarding.lifecycle` v1 用同一编号跟踪从申请、设计、签署、研发往返、试装、发布到首单交接的全过程。`domain-onboarding.intake` v1 只交付 H1 已签定义。自带和外部 L3 都可以接续办理。详见[接入协议](../../docs/design/reference/domain-service-api.md#领域接入与交接)和[接入服务](../../docs/plugins/domain-onboarding.md#接入服务)。

用 `python3 build.py /absolute/path/domain-onboarding.zip` 构建接入包。独立构建设置 `DEVDESK_SDK` 为解压后的 SDK 路径，安装其 requirements.txt，使用 Node 24 和对应 Python 环境。

启用接入包后，可在工作台外层的「基础组件」「角色与代理」「流程与规范」查看本包条目（来源标记为 DO）。从「领域接入」创建项目和事项时，既可直接用文字起步，也可分批补充文档、图片等混合材料。分析师、架构师和独立评审协作产出供业务方确认的定义（H1），签署后委托研发或直接装配，再经隔离试装（H2）、上线审批（H3）与首单交接。

岗位技能里共用的文字和验收规则表由 [skill-blocks.py](../../scripts/release/skill-blocks.py) 从一处生成，改完运行 `python3 scripts/release/skill-blocks.py --write`。

- [包清单](domain.json) · [声明式目录](catalog/manifest.json) · [默认绑定](catalog/defaults.json) · [领域服务](services/)（每个服务一个目录，[共享库](shared/)由 SDK 构建时链接）
- [包内导航与配置](../../sdk/domain/lib/workbench.mjs) · [原始材料和分页清单](attachments.mjs)
- [业务分析师](ANALYSIS.md) · [接入主管](COORDINATION.md) · [软件委托](DELEGATION.md)
- [接入工作台](web.mjs) · [部署与使用说明](../../docs/plugins/domain-onboarding.md)

选择「向已有领域包新增业务」，或从其他已激活包点击「新增业务」进入。分析师会核对既有业务、触发与交接条件，架构师增量合并完整定义，独立评审核对新旧反例。签署绑定原包摘要和公开来源。遇到目标变更须重新复核，研发交接仅限原软件项目。[配置来源和装配业务页面](../../docs/sdk/cli-and-packaging.md#已有领域包新增业务)。
