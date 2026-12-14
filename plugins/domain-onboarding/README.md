# 领域接入

用 `python3 build.py /absolute/path/domain-onboarding.zip` 构建接入包。独立构建设置 `DEVDESK_SDK` 为解压后的 SDK 路径，安装其 requirements.txt，使用 Node 24 和对应 Python 环境。

打开接入包后，可在左侧查看「基础组件」「角色与代理」「流程与规范」。从「领域接入」创建项目和事项。默认流程允许文字起步或添加多批混合材料，由分析师、架构师和独立评审协作产出供人确认的定义。如需工作簿试算、试装和上线，在「接入目标」选择「双表制表 · 试装与上线」。

- [通用领域包定义和岗位方法](definition.mjs) · [岗位、工作流与交付契约](model.mjs)
- [包内导航与配置](catalog.mjs) · [原始材料和分页清单](attachments.mjs)
- [业务分析师](ANALYSIS.md) · [接入主管](COORDINATION.md) · [软件委托](DELEGATION.md)
- [接入工作台](web.mjs) · [部署说明与阶段记录](../../docs/plugins/domain-onboarding.md)
