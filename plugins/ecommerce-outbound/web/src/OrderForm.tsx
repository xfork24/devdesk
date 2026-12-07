import { useRef, useState } from "react";
import {
  ActionButton,
  ActionForm,
  ActionInput,
  ActionSelect,
  useDomain,
} from "@devdesk/web-sdk";
import { beijingTime } from "./beijing-time";
import { ENTITY_TYPES, errorMessage } from "./types";

export function OrderForm({
  onCreated,
}: {
  onCreated: (id: string, orderNumber: string) => void;
}) {
  const { epoch, project, request } = useDomain();
  const panel = useRef<HTMLDetailsElement>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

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
    setBusy(true);
    setError("");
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
          created_at: beijingTime(),
        },
      });
      onCreated(entityId, orderNumber.trim());
      if (panel.current) panel.current.open = false;
      setOrderNumber(`ORD-${Date.now().toString().slice(-6)}`);
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  return (
    <details className="eo-card eo-disclosure" ref={panel}>
      <summary>
        <h2>新建订单</h2>
      </summary>
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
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
            <ActionButton type="submit" disabled={busy}>
              录入订单
            </ActionButton>
          </div>
        </div>
      </ActionForm>
    </details>
  );
}
