# Web 与 Host 的代码衔接

Web 是 Rust 服务的客户端。本页补齐从界面动作到 RPC、SSE 和查询缓存的阅读路线，不将前端当作另一个 Rust crate。

## 请求入口

[index.html](../../web/src/core/index.html) 是 Web Core 的 HTML 源码入口，由 [core-main.tsx](../../web/src/core/core-main.tsx) 挂载界面。[DomainWorkbench.tsx](../../web/src/core/DomainWorkbench.tsx) 读取活动代次并加载贡献。[软件领域入口](../../plugins/software-development/web/entry.tsx) 用 [SDK](../../web/src/sdk/domain-sdk.ts) 获取项目上下文，在共享布局中渲染[领域工作台](../../plugins/software-development/web/src/App.tsx)的业务页面。组件通过传入的 request 调用 Host，统一处理超时、错误和作用域。

请求和未完全类型化的数据边界定义在 [rpc-types.ts](../../web/src/sdk/rpc-types.ts)。Row/Request 是现有宽类型边界；新组件已知的 Props、状态和返回结构应使用具体类型，不能把 Row 当作已经通过校验的证明。

Host 通过 `--web-dir` 提供独立的 Web Core，领域页面来自活动 ZIP 的 `/domain-assets/` 路由。Web Core 检查活动代次、渲染器、SDK 和 Kit，再挂载选定的贡献。软件开发和电商出库各自编译 `workbench.mjs`，ES 模块在浏览器中导入 Web Core 提供的共享 React 和 Kit。 [Web 构建入口](../../web/vite.core.config.ts) · [领域页面构建配置](../../sdk/domain/vite.mjs) · [电商页面入口](../../plugins/ecommerce-outbound/web/entry.tsx)

## 配置与运行查询

| 模块 | 作用 |
|---|---|
| [configuration-client.ts](../../web/src/sdk/configuration-client.ts) | 配置/模型目录查询、版本观察、缓存失效与会话隔离 |
| [runtime-state.ts](../../web/src/sdk/runtime-state.ts) | 工程命令和事件使相关运行查询失效 |
| [query-cache.ts](../../web/src/sdk/query-cache.ts) | 有界查询缓存 |
| [use-read-request.ts](../../web/src/sdk/use-read-request.ts) | 组件读取请求与取消处理 |
| [useRuntimeRefresh.ts](../../web/src/kit/useRuntimeRefresh.ts) | 运行页按事件和作用域刷新 |

configuration 的目录版本、runtime 的显示 generation 和业务修改 expected_revision 不能互相替代。迟到响应需要核对请求身份，切项目后旧响应不能写进新项目页面。

## 从页面到业务

[ProjectSettings.tsx](../../plugins/software-development/web/src/ProjectSettings.tsx) 管理项目设置，[WorkflowTeamManager.tsx](../../plugins/software-development/web/src/WorkflowTeamManager.tsx) 提供团队主管视图；[WorkflowInstanceView.tsx](../../web/src/kit/WorkflowInstanceView.tsx) 展示流程；[WorkflowStepInput.tsx](../../web/src/kit/WorkflowStepInput.tsx) 处理步骤输入；[ManagerInteraction.tsx](../../plugins/software-development/web/src/ManagerInteraction.tsx) 组织交互决定。

这些组件提交对象和原版本，Host 记录可信来源并执行 core 规则。不要在组件中以本地状态推导永久终态，也不要在冲突后自动更新原版本再重发。

步骤材料链接标注「输入」或「输出」。展开步骤时，`query.workflow_executions` 的 `material_references` 视图按确切执行读取输入清单和输出索引。执行记录详情复用同一份输入清单，历史步骤仍指向当时接收的材料。

## 修改和测试

新增查询时确认数据范围与大小；新增 mutation 时确认版本来源、草稿保留、忙碌和失败显示；新增事件处理时确认不会使每条 token 消息都触发全页面查询。

测试入口：[project-isolation.spec.ts](../../tests/browser/software-development/project-isolation.spec.ts)、[workspace-refresh.spec.ts](../../tests/browser/software-development/workspace-refresh.spec.ts)、[settings-concurrency.spec.ts](../../tests/browser/software-development/settings-concurrency.spec.ts)、[workflow-approvals.spec.ts](../../tests/browser/software-development/workflow-approvals.spec.ts)。风格与异步约定见[Web 规范](standards/web.md)。
