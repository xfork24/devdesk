# 两套生产工作台改造记录

2026-12-15，代码提交 `493a7e40`。本文记录基础检查和两个工作台的统一回归。真实业务验收另记。

## 服务与工作台

| 包 | L2 声明与执行 | L3 接入 |
| --- | --- | --- |
| [软件开发 0.6.67](../../plugins/software-development.md#服务受理和设计交付) | 84 个工作台操作和 3 个后台操作。接单、解析当前配置、启动 Feature 并等待真实设计评审。复用工程扩展、现有委托和原审批 | 保留原队列、设置、工作流与讨论。在项目总览增加收件入口 |
| [领域接入 0.4.2](../../plugins/domain-onboarding.md#接入服务) | 71 个工作台操作和 5 个后台操作。接单、核对目标基线、按已保存的配置启动、登记执行和取回 H1 定义 | 保留原接入申请、历史、访谈、配置、审批和交接。在「我的接入」增加收件入口 |

[Web SDK](../../../web/src/sdk/domain-services.ts)负责把已声明的组件调用映射到服务版本和操作名。内联工作台及隔离页面复用既有缓存、错误处理和操作员确认。[Host](../../../crates/host/src/services/workbench.rs)按实际包解析操作，核对查询或命令、项目、固定参数和底层能力。父桥拒绝对已迁移方法的直接请求。工作台权限、服务凭据和后台专用动作分开处理，外部网站不能借用工作台的权限。

[服务收件入口](../../../web/src/kit/ServiceRequests.tsx)按项目读取进度、答复单项补问、进入已有业务执行、取件及独立签收。状态更新时间和未提交的答复相互独立。服务命令在 Host 按版本和调用身份处理。原有手工创建仍按相应的工作台短命令办理，无须先建立独立外部订单。

## 基础检查

证据目录为本机 `review/domain-services/workbenches/`。使用测试项目、隔离 Host、手动调度和测试身份，未使用生产用户凭据。

| 检查 | 结果与证据 |
| --- | --- |
| [两包真实请求](../../../tests/entrypoints/workbench_services.py) | 两包分别通过。外部请求经受理、不同人员确认、落入单一真实业务队列、启动、项目绑定检查和外部取消。首次排查发现取消权限不足，修正执行权限后重跑通过，见 `service-smoke-2.log` |
| [接入工作台跨端接续](../../../tests/browser/kernel/workbench-services.spec.ts) | Chromium 通过。独立服务身份提交，真实隔离工作台读取同一待办并确认，外部取消，工作台恢复到已取消。检查线上方法为服务操作，见 `bridge-smoke.log` |
| [签署、正文和签收](../../../tests/entrypoints/workbench_service_receipt.py) | 无自带前端的 SDK 稿件业务通过。错误稿件拒签，按原执行签署后下载的文件与该执行输出一致，摘要和修订错误的签收被拒，正确签收可重放，见 `receipt.log` |
| Web TypeScript 与 ESLint | 修改范围通过，见 `web-ts.log`、`web-lint.log` |

## 统一回归

使用发行版 Host 和正式 Web Core。以下路径均相对于本机 `review/domain-services/`。

- 两包接单、确认、启动和取消通过，独立 SDK 稿件签署和签收通过。见 `final/workbench_services.py.log`、`final/workbench_service_receipt.py.log`。
- 浏览器首轮共 211 项，208 项通过。三项精确列表与已有产品不一致，一项缺少管理员工具引用的第 3 版，另两项缺少 Extended Tools 页签。补齐预期后逐项定向复测，三项全部通过。首轮见 `final/browser.log`，复测见 `workbenches/browser-usage.log`、`workbenches/browser-permission.log`、`workbenches/browser-tab-order.log`。测试修订为 `ed8ee3e8`、`5ee90066`。
- [领域接入签署流程](../../../tests/entrypoints/onboarding_web.py)采用隔离数据集和合成业务角色。测试夹具原来遗漏工作台首页、服务操作和历史对象，报表更正也需从业务总览进入。同步夹具和浏览器脚本后，需求、验收和上线三次签署通过，两次试算下载、首单接收与复算、更正、关联修订和缺陷草稿通过。见 `workbenches/onboarding-web-service.log` 和 `workbenches/onboarding-web-service.json`。测试修订为 `bf17b042`。

## 范围说明

- 两包均复用单 Host 的服务、工作流和审批。外部令牌可提交并跟踪本范围的请求、按合同答复和签收。完整配置、研发执行管理、受信决定等仍由已授权工作台办理。
- 软件开发以已确认设计作为服务阶段交付，领域接入以 H1 定义作为服务阶段交付。受理、普通补问或队列入库不会产生这些文件。当前签署须绑定本次步骤的输入摘要与输出标识，稿件和签署的来源分别可核对。
- 两包基础检查只验证到已配置的真实工作流启动和停止。稿件夹具只证明通用签署与收件机制。SW2 的真实工程产物、SW3 的返工、ON1 至 ON3 的真实签署和跨包委托链需按[联合验收方案](ACCEPTANCE.md)单独记录。不可从技术夹具结果推断生产业务签署。
