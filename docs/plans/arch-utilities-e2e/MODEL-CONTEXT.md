# 模型上下文核对

2026-12-22 14:24，读取 4317 的两个项目 query.configuration_records，与 kernel/core/models 的 7 个定义逐项比对，一致。本地全局与项目库未发现额外模型定义。15 个岗位，23 个受支持的 Harness 与模型组合，共 345 项。见 [实际配置](../../../target/arch-utilities/records/models.json)。glm-ocr 是本地资料处理引擎，未作为对话 Agent 绑定。

| 模型 | 配置上下文 | 单次输出上限 | 依据 |
|---|---:|---:|---|
| deepseek-flash、deepseek-v4-pro | 1,048,576 | 393,216 | [DeepSeek 目录](https://api-docs.deepseek.com/api/list-models/) 与 [定价及规格](https://api-docs.deepseek.com/quick_start/pricing/) |
| MiniMax-M3、MiniMax-M3.1-Flash | 1,000,000 | 524,288 | [MiniMax 文本生成](https://platform.minimax.io/docs/guides/text-generation) |
| glm-5.3、glm-5.3-flash | 1,000,000 | 131,072 | [智谱 GLM-5.3 Flash](https://docs.bigmodel.cn/cn/guide/models/vlm/glm-5.3-flash) 的 1M、128K 口径。文档未精确到个位，未额外假定 1,048,576 |
| GPT-6.2 Sol High | 按登录账号、CLI 版本和模型读取 | OAuth 服务管理 | [Codex 配置项](https://developers.openai.com/ja-JP/docs/config-file/config-reference) 与 [API 模型](https://developers.openai.com/api/docs/models/gpt-6.2-sol) 对应不同运行环境 |

前六款未发现配置缩小。原生提供方控制的窗口可能受账号和服务限制，不能将目录上限理解成单次可用输入量，还要留出工具、指令、输出等空间。这轮仅对 Pi + GLM 5.3 Flash 做了真实请求，其余核对配置、适配路径和测试，未跨模型发任务。

Codex 本机 CLI 0.177.4 目录的 GPT-6.2 Sol 默认 500,000，上限 872,000，有效比例 95%。DevDesk 托管 CLI 0.167.0 未登录，离线 model/list 无该条目。离线 thread/start 接受了 872,000 的配置格式，不能证明服务端提供该额度。已改为托管目录与版本匹配时在新建、续接线程显式传 model_context_window，冷启动先请求目录。缺乏可信上限时仍由提供方决定，未挪用本机账号或强填 API 值。见 [代码差异](../../../target/arch-utilities/records/model-context.patch)。首次本地编译因 Rust 路径变量已移动失败，改为从工作根目录定位缓存后相关测试 15 项通过。实际托管账号最大值仍未实测。

## 临时切换后的更新

17:39 登录后的托管 0.167.0 目录已返回 gpt-6.2-sol，默认 500,000，上限 872,000，有效比例 95%。Host 按目录上限向新会话传参。目录上限不是实测成功处理的输入长度。
