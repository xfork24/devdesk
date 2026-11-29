import { useCallback, useEffect, useState } from "react";
import {
  ActionButton,
  ActionForm,
  ActionInput,
  ActionSelect,
  displayText,
  useDomain,
} from "@devdesk/web-sdk";
import { OutboundShell } from "./OutboundShell";
import {
  CONTRIBUTIONS,
  ENTITY_TYPES,
  WORKFLOW_REFS,
  errorMessage,
  type EntityItem,
} from "./types";

function workflowStatusLabel(entity: EntityItem): string {
  const last = entity.workflow?.last;
  if (entity.workflow?.active) {
    return `执行中（${last?.status || "running"}）`;
  }
  if (last) return `最近：${last.status}`;
  return "待发起";
}

export function OrdersQueuePage() {
  const { epoch, events, navigate, project, request } = useDomain();
  const [items, setItems] = useState<EntityItem[]>([]);
  const [loading, setLoading] = useState(false);
  const [busyId, setBusyId] = useState("");
  const [error, setError] = useState("");
  const [statusMessage, setStatusMessage] = useState("");

  // New order form state
  const [orderNumber, setOrderNumber] = useState("ORD-20261129-001");
  const [customerName, setCustomerName] = useState("林青");
  const [customerPhone, setCustomerPhone] = useState("13800138000");
  const [serviceLevel, setServiceLevel] = useState<"standard" | "express">(
    "express",
  );
  const [province, setProvince] = useState("浙江省");
  const [city, setCity] = useState("杭州市");
  const [district, setDistrict] = useState("余杭区");
  const [street, setStreet] = useState("文一西路 969 号");
  const [sku, setSku] = useState("SKU-MUG-01");
  const [itemName, setItemName] = useState("陶瓷保温杯");
  const [quantity, setQuantity] = useState("2");
  const [unitPrice, setUnitPrice] = useState("120");
  const [shippingFee, setShippingFee] = useState("12");

  const load = useCallback(async () => {
    if (!project.id) {
      setItems([]);
      return;
    }
    setLoading(true);
    setError("");
    try {
      const result = await request(
        "query.domain.entities",
        {
          epoch,
          project_id: project.id,
          types: [
            ENTITY_TYPES.order,
            ENTITY_TYPES.salesOrder,
            ENTITY_TYPES.shipment,
            ENTITY_TYPES.deliveryReceipt,
          ],
          limit: 100,
        },
        { fresh: true },
      );
      setItems(Array.isArray(result?.records) ? result.records : []);
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setLoading(false);
    }
  }, [epoch, project.id, request]);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    if (!project.id) return;
    const source = events(project.id);
    source.onmessage = () => {
      void load();
    };
    return () => source.close();
  }, [events, load, project.id]);

  async function createOrder() {
    if (!project.id) return;
    const qty = Number.parseInt(quantity, 10);
    const price = Number(unitPrice);
    const shipping = Number(shippingFee);
    if (!Number.isInteger(qty) || qty <= 0) {
      setError("数量必须是正整数");
      return;
    }
    const total = Math.round((qty * price + shipping) * 100) / 100;
    setBusyId("create-order");
    setError("");
    setStatusMessage("");
    try {
      const entityId = crypto.randomUUID();
      await request("domain.entity.put", {
        epoch,
        project_id: project.id,
        entity_id: entityId,
        type_ref: ENTITY_TYPES.order,
        command_id: crypto.randomUUID(),
        expected_revision: 0,
        data: {
          order_number: orderNumber.trim(),
          customer_name: customerName.trim(),
          customer_phone: customerPhone.trim(),
          service_level: serviceLevel,
          address: {
            province: province.trim(),
            city: city.trim(),
            district: district.trim(),
            street: street.trim(),
          },
          items: [
            {
              sku: sku.trim(),
              name: itemName.trim(),
              quantity: qty,
              unit_price: price,
            },
          ],
          discount: 0,
          shipping_fee: shipping,
          total_amount: total,
          payment_status: "paid",
          created_at: new Date().toISOString(),
        },
      });
      setStatusMessage(`已录入订单 ${orderNumber.trim()}`);
      setOrderNumber(`ORD-${Date.now().toString().slice(-6)}`);
      await load();
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusyId("");
    }
  }

  async function startWorkflow(entity: EntityItem, workflowRef: string) {
    if (!project.id) return;
    setBusyId(entity.id);
    setError("");
    setStatusMessage("");
    try {
      const started = await request("domain.workflow.start", {
        epoch,
        project_id: project.id,
        entity_id: entity.id,
        expected_revision: entity.revision,
        workflow_ref: workflowRef,
        command_id: crypto.randomUUID(),
        mode: "rust",
      });
      navigate({
        view: CONTRIBUTIONS.fulfillment,
        params: {
          entity_id: entity.id,
          execution_id: String(started.execution_id || ""),
        },
      });
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusyId("");
    }
  }

  function openWorkflow(entity: EntityItem) {
    const executionId = entity.workflow?.last?.id || "";
    navigate({
      view: CONTRIBUTIONS.fulfillment,
      params: {
        entity_id: entity.id,
        ...(executionId ? { execution_id: executionId } : {}),
      },
    });
  }

  const orders = items.filter((item) => item.type_ref === ENTITY_TYPES.order);
  const salesOrders = items.filter(
    (item) => item.type_ref === ENTITY_TYPES.salesOrder,
  );
  const shipments = items.filter(
    (item) => item.type_ref === ENTITY_TYPES.shipment,
  );
  const receipts = items.filter(
    (item) => item.type_ref === ENTITY_TYPES.deliveryReceipt,
  );

  return (
    <OutboundShell
      active={CONTRIBUTIONS.orders}
      title="订单与出库队列"
      subtitle="从原始订单下单、库房出库到物流签收的三段式履约队列。"
    >
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      {statusMessage && <p role="status">{statusMessage}</p>}

      <section className="eo-card" aria-label="新建订单">
        <div className="eo-card-header">
          <h2>新建订单</h2>
          <ActionButton
            type="button"
            disabled={loading}
            onClick={() => void load()}
          >
            刷新队列
          </ActionButton>
        </div>
        <ActionForm
          className="eo-form"
          onSubmit={(event) => {
            event.preventDefault();
            void createOrder();
          }}
        >
          <label className="eo-field">
            订单号
            <ActionInput
              value={orderNumber}
              onChange={(event) => setOrderNumber(event.target.value)}
              required
            />
          </label>
          <label className="eo-field">
            客户姓名
            <ActionInput
              value={customerName}
              onChange={(event) => setCustomerName(event.target.value)}
              required
            />
          </label>
          <label className="eo-field">
            联系电话
            <ActionInput
              value={customerPhone}
              onChange={(event) => setCustomerPhone(event.target.value)}
              required
            />
          </label>
          <label className="eo-field">
            服务等级
            <ActionSelect
              value={serviceLevel}
              onChange={(event) =>
                setServiceLevel(event.target.value as "standard" | "express")
              }
            >
              <option value="express">加急（express）</option>
              <option value="standard">标准（standard）</option>
            </ActionSelect>
          </label>
          <label className="eo-field">
            省份
            <ActionInput
              value={province}
              onChange={(event) => setProvince(event.target.value)}
            />
          </label>
          <label className="eo-field">
            城市
            <ActionInput
              value={city}
              onChange={(event) => setCity(event.target.value)}
            />
          </label>
          <label className="eo-field">
            区县
            <ActionInput
              value={district}
              onChange={(event) => setDistrict(event.target.value)}
            />
          </label>
          <label className="eo-field">
            详细地址
            <ActionInput
              value={street}
              onChange={(event) => setStreet(event.target.value)}
            />
          </label>
          <label className="eo-field">
            商品 SKU
            <ActionInput
              value={sku}
              onChange={(event) => setSku(event.target.value)}
              required
            />
          </label>
          <label className="eo-field">
            商品名称
            <ActionInput
              value={itemName}
              onChange={(event) => setItemName(event.target.value)}
              required
            />
          </label>
          <label className="eo-field">
            订购数量
            <ActionInput
              type="number"
              min={1}
              value={quantity}
              onChange={(event) => setQuantity(event.target.value)}
              required
            />
          </label>
          <label className="eo-field">
            单价（元）
            <ActionInput
              type="number"
              min={0}
              step="0.01"
              value={unitPrice}
              onChange={(event) => setUnitPrice(event.target.value)}
              required
            />
          </label>
          <label className="eo-field">
            运费（元）
            <ActionInput
              type="number"
              min={0}
              step="0.01"
              value={shippingFee}
              onChange={(event) => setShippingFee(event.target.value)}
              required
            />
          </label>
          <div className="eo-field eo-field-wide">
            <div className="eo-actions">
              <ActionButton type="submit" disabled={busyId === "create-order"}>
                录入订单
              </ActionButton>
            </div>
          </div>
        </ActionForm>
      </section>

      <div className="eo-grid">
        <section className="eo-card" aria-label="待确认订单">
          <div className="eo-card-header">
            <h2>待确认订单</h2>
            <span className="eo-count">{orders.length}</span>
          </div>
          {orders.length === 0 ? (
            <p className="eo-empty">暂无原始订单。</p>
          ) : (
            <ul className="eo-list">
              {orders.map((order) => (
                <li className="eo-row" key={order.id}>
                  <div className="eo-row-top">
                    <strong>{displayText(order.data.order_number)}</strong>
                    <span className="eo-status-badge">
                      {workflowStatusLabel(order)}
                    </span>
                  </div>
                  <div className="eo-meta">
                    {displayText(order.data.customer_name)} · 金额 ¥
                    {displayText(order.data.total_amount)} ·{" "}
                    {displayText(order.data.address?.province)}
                    {displayText(order.data.address?.city)}
                  </div>
                  <div className="eo-actions">
                    {!order.workflow?.active &&
                      order.workflow?.last?.status !== "completed" && (
                        <ActionButton
                          type="button"
                          disabled={busyId === order.id}
                          onClick={() =>
                            void startWorkflow(
                              order,
                              WORKFLOW_REFS.orderPlacement,
                            )
                          }
                        >
                          发起下单流程
                        </ActionButton>
                      )}
                    {(order.workflow?.active || order.workflow?.last) && (
                      <ActionButton
                        type="button"
                        onClick={() => openWorkflow(order)}
                      >
                        查看履约流程
                      </ActionButton>
                    )}
                  </div>
                </li>
              ))}
            </ul>
          )}
        </section>

        <section className="eo-card" aria-label="待出库销售订单">
          <div className="eo-card-header">
            <h2>待出库销售订单</h2>
            <span className="eo-count">{salesOrders.length}</span>
          </div>
          {salesOrders.length === 0 ? (
            <p className="eo-empty">暂无销售订单。</p>
          ) : (
            <ul className="eo-list">
              {salesOrders.map((so) => (
                <li className="eo-row" key={so.id}>
                  <div className="eo-row-top">
                    <strong>{displayText(so.data.sales_order_no)}</strong>
                    <span className="eo-status-badge">
                      {workflowStatusLabel(so)}
                    </span>
                  </div>
                  <div className="eo-meta">
                    原单 {displayText(so.data.order_number)} · 承诺发货{" "}
                    {displayText(so.data.promised_ship_by)}
                  </div>
                  <div className="eo-actions">
                    {!so.workflow?.active &&
                      so.workflow?.last?.status !== "completed" && (
                        <ActionButton
                          type="button"
                          disabled={busyId === so.id}
                          onClick={() =>
                            void startWorkflow(
                              so,
                              WORKFLOW_REFS.warehouseOperations,
                            )
                          }
                        >
                          开始出库
                        </ActionButton>
                      )}
                    {(so.workflow?.active || so.workflow?.last) && (
                      <ActionButton
                        type="button"
                        onClick={() => openWorkflow(so)}
                      >
                        查看库房流程
                      </ActionButton>
                    )}
                  </div>
                </li>
              ))}
            </ul>
          )}
        </section>

        <section className="eo-card" aria-label="在途发货单">
          <div className="eo-card-header">
            <h2>在途发货单</h2>
            <span className="eo-count">{shipments.length}</span>
          </div>
          {shipments.length === 0 ? (
            <p className="eo-empty">暂无发货单。</p>
          ) : (
            <ul className="eo-list">
              {shipments.map((shipment) => (
                <li className="eo-row" key={shipment.id}>
                  <div className="eo-row-top">
                    <strong>{displayText(shipment.data.shipment_no)}</strong>
                    <span className="eo-status-badge">
                      {workflowStatusLabel(shipment)}
                    </span>
                  </div>
                  <div className="eo-meta">
                    仓库 {displayText(shipment.data.warehouse_code)} ·{" "}
                    {displayText(shipment.data.total_weight_kg)} kg
                  </div>
                  <div className="eo-actions">
                    {!shipment.workflow?.active &&
                      shipment.workflow?.last?.status !== "completed" && (
                        <ActionButton
                          type="button"
                          disabled={busyId === shipment.id}
                          onClick={() =>
                            void startWorkflow(
                              shipment,
                              WORKFLOW_REFS.logisticsDelivery,
                            )
                          }
                        >
                          开始配送
                        </ActionButton>
                      )}
                    {(shipment.workflow?.active || shipment.workflow?.last) && (
                      <ActionButton
                        type="button"
                        onClick={() => openWorkflow(shipment)}
                      >
                        查看物流流程
                      </ActionButton>
                    )}
                  </div>
                </li>
              ))}
            </ul>
          )}
        </section>
      </div>

      {receipts.length > 0 && (
        <section className="eo-card" aria-label="已签收凭证">
          <div className="eo-card-header">
            <h2>已签收凭证</h2>
            <span className="eo-count">{receipts.length}</span>
          </div>
          <ul className="eo-list">
            {receipts.map((receipt) => (
              <li className="eo-row" key={receipt.id}>
                <div className="eo-row-top">
                  <strong>{displayText(receipt.data.receipt_no)}</strong>
                  <span className="eo-status-badge eo-status-ok">
                    {displayText(receipt.data.status)}
                  </span>
                </div>
                <div className="eo-meta">
                  运单 {displayText(receipt.data.waybill_no)} · 签收人{" "}
                  {displayText(receipt.data.signed_by)} ·{" "}
                  {displayText(receipt.data.signed_at)}
                </div>
              </li>
            ))}
          </ul>
        </section>
      )}
    </OutboundShell>
  );
}
