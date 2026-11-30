# 电商出库工作台

`ecommerce-outbound-0.1.0.zip` 按店铺项目管理订单到签收的过程。每阶段使用内核提供的对象、工作流、权限和证据记录。领域包自带对象定义、三份工作流、处理器和页面。店铺项目按标题创建，所需主数据也在项目内维护。 [领域清单](../../plugins/ecommerce-outbound/domain.json) · [对象与关系](../../plugins/ecommerce-outbound/entity-types/outbound.json)

## 从订单到签收

1. 启动 Host 和 Web Core，准备固定的领域 Worker 镜像。在「领域管理」导入并激活电商出库 ZIP。为需要模型的岗位准备相应 Harness 与凭据。 [运行指南](run-binary.md#领域工作台独立发行)
2. 在「订单与出库队列」创建或选择店铺项目。在「出库设置」维护仓库、承运商和库存商品，再核对项目采用的流程和规范。
3. 返回队列录入订单，点「发起下单流程」。销售订单进入队列后点「开始出库」。发货单生成后点「开始配送」。
4. 在「履约工作台」跟踪执行、检查产物、提交人工补充并确认需要人审的步骤。通过后回到队列查看下一阶段的对象。

| 流程 | 输入与主要步骤 | 完成后登记 |
|---|---|---|
| [下单](../../plugins/ecommerce-outbound/catalog/workflows/ecommerce-outbound.workflow-order-placement-v1.json) | 原始订单 `order`。校验订单和库存信息，审核风险并取得人工确认 | 销售订单 `sales-order` |
| [库房操作](../../plugins/ecommerce-outbound/catalog/workflows/ecommerce-outbound.workflow-warehouse-operations-v1.json) | 销售订单。分配库存，生成拣货单，登记实拣，装箱并独立质检 | 发货单 `shipment` |
| [物流配送](../../plugins/ecommerce-outbound/catalog/workflows/ecommerce-outbound.workflow-logistics-delivery-v1.json) | 发货单。选择承运商、制定发运计划、提交在途扫描，按条件处理异常并确认签收 | 签收凭证 `delivery-receipt` |

流程用 `operation_evidence` 约束接纳、交接及签收。缺少人工确认、出现短拣或未解决的在途异常时，门禁保留拒绝原因。按流程补充材料或返工后再推进。没有异常时，条件步骤合法进入 `skipped`，验证器按其余已封存事实核对签收。三个流程使用店铺对象及流程输入中的业务数据，领域处理器在内核的受限 Worker 中执行。 [证据合同](kernel-sdk.md#8-工作流扩展点) · [处理器](../../plugins/ecommerce-outbound/runtime/worker.mjs)

## 代码与验证

浏览器页面通过公开 Web SDK 与 Kit 访问 Host。客户端可通过 `query.domain.contribution` 读「订单与出库队列」「履约工作台」「出库设置」的声明式投影。自动化验收包含仅安装电商出库包的浏览器流程，以及三阶段对象、条件分支、门禁和返工的内核测试。 [贡献声明](../../plugins/ecommerce-outbound/ui/contributions.json) · [浏览器用例](../../tests/browser/ecommerce-outbound/outbound.spec.ts) · [内核验收](../../crates/adapters/tests/ecommerce_outbound.rs)
