# arch-utilities / piling-report 端到端验收

本次从 DevDesk 11ab8eddeb006d6758c3deb163caddd752ab9e83 开始，使用全新 ./data 和本机 4317。原始需求见 [requirement.md](requirement.md)，下载件与仓库合并稿 SHA-256 均为 e1fc8f159df99d2aba54ed6b237ea85cbefbb0b5cdfc4493f0d29365fafc9db7。

1. 通过内置接入服务发起新建申请，由接入主管调度工程岗位执行仓库创建与模板初始化。仅针对 xfork24/arch-utilities 私有仓库操作。备份库 arch-utilities-round1 不参与开发。
2. 两个团队均使用 agent_auto、受管 Pi 和 glm-5.3-flash。核对保存配置与实际会话。平台 L1 调用独立的本地 GLM-OCR。
3. 接入主管调度访谈、架构设计和独立审查。按委托代行人工确认，逐项审核 H1、研发授权、H2、H3。交付由软件团队主管调度。记录重试、超时、返工与恢复依据，优先从原流程继续。
4. 审阅候选 Diff、回归与试装证据。原图 01、撤销反例、回归 02 共用隔离环境，80% 缩放图单独留验。禁止抄用备份实现或人工补齐 OCR 结果。
5. 核对签署版本、发布激活、首单交接、工作台原图与确认、Excel 内容、批次持久化和访问权限。查询远端提交图及 CI，分别核对模板与一次业务交付。保留真实历史。
6. 本目录留存脱敏的节点文件、审批依据、故障及修复记录、最终验收报告。原始会话和含凭据的运行状态留在本机。

## 结项与交付索引

2026-12-22 19:39:16 接入完成。研发和接入主管已结项，末次重启后仍可发现正式试点服务。验收范围和自主性限制以[报告结论](REPORT.md)为准。[上线前试装、签署与交接核对](PRELAUNCH.md)和[完整业务 Diff](software/final.diff)已留存。

[验收报告](REPORT.md)汇总结果与干预，[问题记录](ISSUES.md)说明根因和修复。[已签需求与服务契约](H1.json)保留审批正文和证明标识。研发基线见 [PRD](software/PRD-r1.md) 和 [架构设计](software/DESIGN-r1.md)。后续返工按[统一验收标准](STANDARDS.md)解释，保留原始基线。

17:53 起，两条在途工作流临时切换至 Codex + GPT 6.2 Sol High，默认设置未变。另见[实际用量对比](MODEL-COMPARISON.md)和[上下文核查](MODEL-CONTEXT.md)。

本机的 `target/arch-utilities/records/` 存放各轮工作流快照、回执、调试补丁和回放。监控日志、运行状态分别保存在相邻的 `logs/`、`state/`。清理 target 会删除这些本地明细。
