# 电商出库领域 ZIP

电商出库包 `0.1.21` 是 DevDesk 的第二个正式领域包，验证内核领域无关性与目标 Web SDK 契约。整个包**不声明任何工程扩展组**，也不使用 Git、GitHub、测试配置或代码工作区。详见[电商出库插件文档](../../docs/plugins/ecommerce-outbound.md)。

- **对象模型**：7 种对象类型（`order`、`sales-order`、`shipment`、`delivery-receipt`、`warehouse`、`carrier`、`stock-item`）与带基数的对象关系，定义于 [entity-types/outbound.json](entity-types/outbound.json)。
- **三个首尾衔接的流程**：下单（`workflow-order-placement:3`）、库房操作（`workflow-warehouse-operations:4`）、物流配送（`workflow-logistics-delivery:4`），各自绑定对应对象、通用证据门禁与人工确认/补充路径。
- **13 个纯函数处理器**：全部位于 [runtime/worker.mjs](runtime/worker.mjs)，零第三方依赖，包含 10 个领域工具处理器（`implementation: "domain"`）与 3 个证据验证器。
- **Web 工作台**：业务页包括履约工作台（首页）和履约设置。履约工作台按订单组织下单、库房处理和配送流程，左侧查询和翻页，右侧显示选中的流程详情。角色讨论、流程与规范、角色与代理、基础组件、历史记录和设置使用当前领域的目录及项目。页面通过 `@devdesk/web-sdk` 与 `@devdesk/web-kit` 接入工作台，领域 CSS 使用 `eo-` 前缀。

```bash
python3 plugins/ecommerce-outbound/build.py target/web/ecommerce-outbound.zip
```
