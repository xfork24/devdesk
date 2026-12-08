# 电商出库领域插件（`ecommerce-outbound`）

`plugins/ecommerce-outbound`（当前版本 `0.1.16`，出厂目录版本 `ecommerce-outbound-2`）是 DevDesk 的第二个内置正式领域插件。它覆盖电商履约的**下单审核 → 库房拣配质检 → 物流配送签收**全流程，并且**不声明任何工程扩展组（零 `requires.extensions`，零 `requires.rpc`）**——完全不使用 Git、GitHub、测试配置或代码工作区，是验证内核 L0/L1 领域无关性与 `@devdesk/web-sdk` / `@devdesk/web-kit` 契约的标准参考实现。

---

## 插件清单与纯 L0/L1 架构

`plugins/ecommerce-outbound/domain.json` 仅使用最精简的领域包声明：

- **标识与版本**：`id: "ecommerce-outbound"`、`version: "0.1.16"`
- **零工程扩展**：无 `requires` 与 `extensions` 字段，所有业务计算均由插件自带的 10 个 `implementation: "domain"` 工具与 3 个 `operation_evidence` 验证器完成。
- **对象类型清单**：`entity_types: "configurations/entity-types/outbound.json"`（打包自 `entity-types/outbound.json`）。
- **运行时入口**：`runtime.entry = "runtime/worker.mjs"`，零第三方依赖、零文件/网络 I/O，共注册 13 个纯函数处理器（完整输入/输出 Schema 均内联声明于 `domain.json`）。
- **Web 呈现目标**：`renderer: "web.react"`、`sdk: 1`、`kit: "0.6"`、`style_prefix: "eo-"`，样式文件 `ui/web/outbound.css`，共 4 个 UI 贡献。

---

## 7 种对象类型与关系链

定义于 `plugins/ecommerce-outbound/entity-types/outbound.json`，分为**四级履约单据链**与**三类主数据**：

```mermaid
flowchart LR
  Order["order:1 订单"] -->|"workflow-order-placement:2"| SalesOrder["sales-order:1 销售订单"]
  SalesOrder -->|"workflow-warehouse-operations:3"| Shipment["shipment:1 发货单"]
  Shipment -->|"workflow-logistics-delivery:3"| Receipt["delivery-receipt:1 签收凭证"]
  Warehouse["warehouse:1 仓库"] -.->|"relation: warehouse (0..16)"| Stock["stock-item:1 库存商品"]
  Carrier["carrier:1 承运商"]
```

### 履约单据对象（4 种）

| 对象类型 | 关系（Relations） | 核心字段 | 绑定工作流与自动建单 |
| --- | --- | --- | --- |
| `ecommerce-outbound.order:1`（订单） | 无 | `order_number`、客户信息、`service_level`（`standard`/`express`）、四级 `address`、`items`、`discount`、`shipping_fee`、`total_amount`、`payment_status`（`paid`/`unpaid`/`pending`）、`created_at` | `workflow-order-placement:2`（输入 `order`，输出 `sales_order` → 自动创建 `sales-order:1` 并建立 `order` 关系） |
| `ecommerce-outbound.sales-order:1`（销售订单） | `order` → `order:1`（`1..1`） | `sales_order_no`（`SO-<order_number>`）、带 `reserved_qty`/`weight_kg`/`volume_cm3`/`fragile` 的商品明细、`promised_ship_by`、`accepted_at` | `workflow-warehouse-operations:3`（输入 `sales_order`，输出 `shipment` → 自动创建 `shipment:1` 并建立 `sales_order` 关系） |
| `ecommerce-outbound.shipment:1`（发货单） | `sales_order` → `sales-order:1`（`1..1`） | `shipment_no`（`SH-<order_number>`）、`warehouse_code`、`destination`、收件人、`packages`（含箱型 `S/M/L/XL`、重量/体积/易碎标记）、`total_weight_kg`、`handover_deadline`、`handover_at` | `workflow-logistics-delivery:3`（输入 `shipment`，输出 `delivery_receipt` → 自动创建 `delivery-receipt:1` 并建立 `shipment` 关系） |
| `ecommerce-outbound.delivery-receipt:1`（签收凭证） | `shipment` → `shipment:1`（`1..1`） | `receipt_no`（`DR-<shipment_no>`）、`waybill_no`、`carrier_code`、`status`（`signed`/`refused`/`damaged`）、`signed_by`、`signed_at`、`proof_ref`、`had_exception` | 终态凭证，无下游工作流 |

### 主数据对象（3 种）

| 对象类型 | 关系 | 关键字段与用途 |
| --- | --- | --- |
| `ecommerce-outbound.warehouse:1`（仓库） | 无 | `code`、`name`、`province`、`city`、`active` —— 供 `warehouse.allocate` 筛选启用仓与同省优先分配 |
| `ecommerce-outbound.carrier:1`（承运商） | 无 | `code`、`name`、`active`、`provinces`、`max_weight_kg`、`services[]`（`level`、`transit_hours`、`max_weight_kg`）—— 供 `logistics.select-carrier` 匹配服务等级与时效 |
| `ecommerce-outbound.stock-item:1`（库存商品） | `warehouse` → `warehouse:1`（`0..16`） | `sku`、`name`、`unit_price`、`weight_kg`、`volume_cm3`、`fragile`、`warehouses[]`（`warehouse_code`、`available_qty`、`bin_location`）—— 供订单校验与库房分配 |

---

## 出厂目录：角色、权限与规范

出厂目录（`catalog/manifest.json`）包含 **6 个岗位/Capability/Agent**、**7 个 Skill**、**19 个 Spec**、**19 个 Delivery Type**、**10 个领域 Tool**、**3 个自定义权限配置**、**3 条工作流**与 **1 套标准（Standard `v3`）**。

### 6 个角色与默认绑定

Standard `v3`（`ecommerce-outbound.standard-outbound-fulfillment:3`）将全部三条工作流注册为根工作流（默认 `workflow-order-placement:2`），默认由 `role-outbound-manager:2` 调度（`catalog/defaults.json` 默认使用 `Codex` + `GPT-6.2 Sol High` + `Docker` 沙箱，可按店铺项目覆盖）：

| 角色（Role） | 默认 Agent | 负责环节 |
| --- | --- | --- |
| `role-order-reviewer:1`（订单审核员） | `agent-order-reviewer:3` | 下单流程风险审核、可更正问题补录与复验 |
| `role-warehouse-planner:1`（库房计划员） | `agent-warehouse-planner:3` | 编制按库位升序排列的拣货单与短拣登记 |
| `role-qc-inspector:1`（质检员） | `agent-qc-inspector:3` | 独立第三方交叉核对订单、分配、实拣与装箱单 |
| `role-logistics-planner:1`（物流专员） | `agent-logistics-planner:3` | 制定发运计划、采集并清洗真实在途扫描事件 |
| `role-exception-handler:1`（异常处理专员） | `agent-exception-handler:3` | 在途异常/超时定性、处置方案与客户通知草稿 |
| `role-outbound-manager:2`（出库流程经理） | `agent-outbound-manager:4` | 三条工作流的 `orchestrator_role_ref` 调度与全局讨论入口 |

### 3 个自定义 Harness 权限配置

所有权限配置均为 `schema_version: 2`、`target_kind: "harness"`，按岗位需要精确收口文件系统读写与工具白名单：

| 权限配置 | `/work` 权限 | 允许工具列表（`tool_refs`） | 使用场景 |
| --- | --- | --- | --- |
| `ecommerce-outbound.permission-read:1`（出库只读权限） | `read` | `codex-native:2`、`workflow-outputs-read:3`、`spec-lint:2` | 默认权限、独立出库质检（`inspect`） |
| `ecommerce-outbound.permission-order-review:1`（订单审核权限） | `read` | 上述 3 项 + **`ecommerce-outbound.order-validate:1`** | 订单审核步骤（`review`），允许人工补充更正字段后主动复验 |
| `ecommerce-outbound.permission-draft:1`（出库起草权限） | `read_write` | `codex-native:2`、`workflow-outputs-read:3`、`spec-lint:2` | 拣货单编制、发运计划、扫描整理与异常处理起草 |

---

## 三条首尾衔接的工作流

所有工作流生成的时间戳均统一采用东八区北京时间格式（`+08:00`），并具备明确的人工确认门禁与异常处置路径。

### 1. 下单流程（`workflow-order-placement:2`，3 阶段 / 3 步骤）

1. **校验（`validate`）**：调用 `ecommerce-outbound.order-validate:1`（注入 `stock-item:1` 快照），核验金额公式 `subtotal - discount + shipping_fee === total_amount`（误差 ≤ 0.01）、四级地址完整性、`payment_status === "paid"` 与 SKU 库存可用性。问题分为可更正（`amount_mismatch`、`missing_address_field`、`payment_not_settled`）与不可更正（`unknown_sku`、`insufficient_stock`）。
2. **审核（`review`）**：`role-order-reviewer:1` 基于封存的 `order_check` 出具 `order_review`（Markdown）与 `corrected_order`（JSON）：
   - 无实质问题 → 输出含「结论：通过」的报告，`corrected_order: {"changed": false}`；
   - 仅存在可更正问题 → 返回 `needs_input` 请人工补充字段，收到后调用 `order-validate` 复验再写入 `corrected_order`；
   - 存在不可更正问题（如库存不足、未知 SKU）→ 直接判「结论：拒绝」；
   - 步骤配置 `confirmation: "human"`，必须经人工确认后才放行。
3. **确认（`accept`）**：通过 `operation_evidence["order-acceptance"]` 验签后，调用 `ecommerce-outbound.order-accept:1` 生成 `sales_order`（承诺发货时限：`express` 为下单后 24 小时、`standard` 为 48 小时，北京时间 `+08:00`），并自动创建关联的 `sales-order:1` 实体。

### 2. 库房操作流程（`workflow-warehouse-operations:3`，4 阶段 / 6 步骤）

1. **计划 (`plan`)**：
   - `allocate`（`warehouse-allocate:1`）：注入启用仓库与库存商品快照。优先寻找能够**整单单仓满足**的仓库（排序：同省优先 → 总可用库存降序 → 仓码升序）；否则按行跨仓拆单，仍无法满足时记录 `shortages` 并标记 `has_shortage: true`。
   - `pick-plan`（`role-warehouse-planner:1`）：按仓库与库位升序编制 `pick_list`，并在有现场短拣时如实记录 `short_picks`。
2. **执行 (`execute`)**：
   - `pick`（`warehouse-pick:1`）：结合 `allocation_plan` 与 `short_picks` 登记实拣记录（校验短拣不得为负且不得超过分配数），标记 `has_short_pick`。
   - `pack`（`warehouse-pack:1`）：按单箱上限（重量 ≤ `30 kg`、体积 ≤ `50000 cm³`）装箱并自动计算箱型（`S`/`M`/`L`/`XL`），**强制将易碎品与普通商品分箱独立封装**。
3. **复核 (`inspect`)**：
   - `inspect`（`role-qc-inspector:1`，只读权限）：独立交叉核对 `sales_order`、`allocation_plan`、`pick_record` 与 `packing_list`，出具 `qc_report`（须含明确「结论：通过」或「结论：不通过」），并经过 **`confirmation: "human"`** 人工确认。
4. **交接 (`handover`)**：
   - `handover`（`warehouse-handover:1`）：经 `operation_evidence["warehouse-handover"]` 门禁验证无缺货（`has_shortage === false`）、无短拣（`has_short_pick === false`）、质检通过且已人工确认后，生成 `shipment`（交接截止时限为 `promised_ship_by` 前 2 小时，`+08:00`），自动创建 `shipment:1` 实体。
   - **缺货与短拣处理**：若 `allocate` 出现缺货或 `pick` 出现短拣，证据门禁会阻断交接发货；操作员可在履约工作台补足仓库库存、触发库房调拨重试或人工取消流程。

### 3. 物流配送流程（`workflow-logistics-delivery:3`，4 阶段 / 7 步骤）

1. **分派 (`assign`)**：
   - `select-carrier`（`logistics-select-carrier:1`）：注入 `carrier:1` 快照，过滤启用、覆盖目标省份、满足整单与服务重量上限的承运商，按「服务等级匹配 → 时效小时数升序 → 最大承重降序 → 编码升序」选优并计算预计送达时间（`+08:00`）。
   - `dispatch-plan`（`role-logistics-planner:1`）：基于发货单与承运方案编制发运计划（严禁编造未发生的在途轨迹）。
2. **在途 (`transit`)**：
   - `dispatch`（`logistics-dispatch:1`）：生成运单号 `WB-<carrier_code>-<shipment_no>`，并对收件人姓名与手机号做脱敏（`masked_recipient`）。
   - `scan`（`role-logistics-planner:1`）：**通过 `needs_input` 向操作人员采集真实在途扫描事件**（Web 端由专用 `ShipmentScanForm` 表单录入），按时间戳升序清洗输出 `scan_events`。
   - `track`（`logistics-track:1`）：校验扫描事件时间单调递增，识别异常状态（`exception`、`damaged`、`lost`、`address_issue`、`delayed`）及超时（最晚扫描时间晚于 `promised_delivery_by` 时自动追加 `overdue`），生成 `tracking_timeline`。
3. **异常 (`exception` —— 条件步骤)**：
   - `exception-review`（`role-exception-handler:1`）：配置 `condition: track.tracking_timeline.has_exception === true`，**仅在途存在异常或超时时触发**；输出异常定性、处置方案与客户通知草稿，必须给出「结论：已处置可签收」或「结论：阻塞」。正常件直接跳过此步。
4. **签收 (`deliver`)**：
   - `deliver`（`logistics-deliver:1`）：经 `operation_evidence["logistics-delivery"]` 门禁确认已发运、异常已处置（若有异常则报告存在且结论非阻塞）、最新扫描状态属于合法终态（`signed`/`refused`/`damaged`）后，生成 `delivery_receipt`（`DR-<shipment_no>`）并要求 **`confirmation: "human"`** 人工确认，完成后自动创建 `delivery-receipt:1` 实体。
   - 当存在外部结果待核对（`needs_reconciliation`）或异常处理判为阻塞时，操作员可通过履约工作台执行人工核对裁定、补充后续扫描返工或取消流程。

---

## 13 个纯函数处理器一览

全部实现位于 `plugins/ecommerce-outbound/runtime/worker.mjs`：

### 10 个领域工具处理器（`implementation: "domain"`）

| 处理器 | 注入对象快照（`core`） | 职责与核心校验 |
| --- | --- | --- |
| `ecommerce-outbound.order.validate` | `stock-item:1` | 合并更正项、核验金额/地址/支付/库存，区分可更正与不可更正问题 |
| `ecommerce-outbound.order.accept` | `stock-item:1` | 再次校验通过后生成 `SO-*` 销售订单并计算 `promised_ship_by`（`+08:00`） |
| `ecommerce-outbound.warehouse.allocate` | `stock-item:1`、`warehouse:1` | 同省单仓优先分配，支持跨仓拆单与缺货明细统计 |
| `ecommerce-outbound.warehouse.pick` | 无 | 叠加 `short_picks` 计算实拣记录，校验短拣合法性 |
| `ecommerce-outbound.warehouse.pack` | 无 | 易碎品独立分箱、单箱 `≤ 30 kg` / `≤ 50000 cm³` 分包并匹配箱型 `S/M/L/XL` |
| `ecommerce-outbound.warehouse.handover` | 无 | 生成 `SH-*` 发货交接单，设定交接截止时间（`promised_ship_by - 2h`） |
| `ecommerce-outbound.logistics.select-carrier` | `carrier:1` | 按启用状态、覆盖省份、承重、服务等级与时效优选承运商 |
| `ecommerce-outbound.logistics.dispatch` | 无 | 生成 `WB-*` 运单并脱敏收件人姓名与电话 |
| `ecommerce-outbound.logistics.track` | 无 | 校验扫描时间单调序、判定异常码与超时（`overdue`）、生成时间线 |
| `ecommerce-outbound.logistics.deliver` | 无 | 校验终态扫描（`signed`/`refused`/`damaged`），生成 `DR-*` 签收凭证 |

### 3 个证据验证器（`operation_evidence`）

| 验证器 | 绑定契约（`contract`） | 守卫操作与规则 |
| --- | --- | --- |
| `ecommerce-outbound.order.authorize` | `order-acceptance` | 守卫 `order-accept` 与 `$completion`：禁止不可更正问题；校验未通过须有 `corrected_order`；审核报告须含通过结论且有 `human_confirmation` |
| `ecommerce-outbound.warehouse.authorize` | `warehouse-handover` | 守卫 `warehouse-handover` 与 `$completion`：禁止缺货与短拣；至少 1 个包裹；质检报告须通过且有 `human_confirmation` |
| `ecommerce-outbound.logistics.authorize` | `logistics-delivery` | 守卫 `logistics-deliver` 与 `$completion`：须已发运；有异常时须存在非阻塞的 `exception_report`；最新扫描须为终态；完成时签收凭证须有 `human_confirmation` |

---

## Web UI 架构与核心页面

`plugins/ecommerce-outbound/ui/contributions.json` 声明 4 个项目级贡献（以「店铺项目」为作用域），样式前缀 `eo-`：

| Contribution ID | 标题 | 默认投影查询 | 导出组件 | 是否首页 |
| --- | --- | --- | --- | --- |
| `ecommerce-outbound.fulfillment` | 履约工作台 | `query.domain.workflow` | `FulfillmentWorkbench` | 是（`home: true`） |
| `ecommerce-outbound.orders` | 履约工作台（对象队列） | `query.domain.entities` | `FulfillmentWorkbench` | 否 |
| `ecommerce-outbound.settings` | 履约设置 | `query.domain.entities` | `OutboundSettings` | 否 |
| `ecommerce-outbound.workbench` | 电商领域工作台 | `query.configuration_index` | `OutboundWorkbench` | 否 |

`plugins/ecommerce-outbound/web/src/` 核心组件职责：

- **`OutboundShell.tsx`**：统一侧栏外壳，集成 `DomainLayout`、`ProjectSelector`（含「新建店铺项目」弹窗）以及履约工作台 / 履约设置 / 领域配置标签导航。
- **`FulfillmentPage.tsx` & `FulfillmentWorkbench.tsx`**：左侧按订单组织并分页查询履约单据链，右侧展示当前选中流程的执行详情、各步产物预览（支持 Markdown/JSON）、缺货调拨/补库入口、人工确认与人工核对（`needs_reconciliation`）面板。
- **`OrderForm.tsx`**：新建原始订单表单，提交至 `domain.entity.put`（附东八区 `beijing-time.ts` 时间戳）。
- **`ShipmentScanForm.tsx`**：面向物流配送 `scan` 步骤 `needs_input` 状态的专用在途扫描事件录入表单，支持多条扫描节点、11 种标准物流状态与发运时间一致性提示。
- **`OutboundSettings.tsx` & `OutboundResourceForm.tsx`**：管理仓库、承运商、库存商品三类主数据的增删改与库存补录，并挂载 `DomainProjectActions`。
- **`OutboundWorkbench.tsx`**：复用 `@devdesk/web-kit` 提供当前领域的角色讨论（默认 `agent-outbound-manager`）、流程与规范、角色与代理、基础组件、历史记录与设置（含 `DomainStorageSection`）。

---

## 演练、构建与测试命令

```bash
# 1. 前端代码规范与类型检查
npm --prefix plugins/ecommerce-outbound/web run lint
npm --prefix plugins/ecommerce-outbound/web run typecheck

# 2. 构建开发/测试用 ZIP（写入 target/web/ecommerce-outbound.zip）
python3 plugins/ecommerce-outbound/build.py target/web/ecommerce-outbound.zip

# 3. 正式发布打包（写入 dist/ecommerce-outbound-0.1.16.zip 及 .sha256）
./scripts/release/package.sh ecommerce-outbound

# 4. 离线单测全部 13 个 Worker 纯函数处理器（经 sdk/domain/worker/bootstrap.mjs 执行）
node --test tests/entrypoints/ecommerce_outbound_handlers.mjs

# 5. 运行电商出库浏览器端到端回归（下单 -> 库房 -> 配送全链路）
DEVDESK_E2E_PORT=4329 npm --prefix web run test:e2e -- tests/browser/ecommerce-outbound/outbound.spec.ts
```

相关文档：[内置领域插件总览](README.md) · [领域平台架构](../design/domain-platform.md) · [Web SDK 参考](../web/sdk.md) · [Web Kit 组件参考](../web/kit.md)
