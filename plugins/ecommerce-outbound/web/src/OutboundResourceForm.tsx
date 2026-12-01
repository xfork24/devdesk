import { useState, type ComponentProps } from "react";
import {
  ActionButton,
  ActionForm,
  ActionInput,
  ActionSelect,
  type Row,
} from "@devdesk/web-sdk";
import type { EntityItem } from "./types";

export type OutboundResource = "warehouse" | "carrier" | "stockItem";

type Location = {
  warehouse_code: string;
  available_qty: number;
  bin_location: string;
};
type Service = {
  level: "standard" | "express";
  transit_hours: number;
  max_weight_kg: number;
};
type FormValues = {
  data: Row;
  relations: Record<string, string[]>;
};

const warehouseDefaults = {
  code: "WH-HZ-01",
  name: "杭州一号仓",
  province: "浙江省",
  city: "杭州市",
  active: true,
};
const carrierDefaults = {
  code: "SF-EXP",
  name: "顺丰速运",
  active: true,
  provinces: ["浙江省", "江苏省", "上海市"],
  max_weight_kg: 50,
};
const stockDefaults = {
  sku: "SKU-MUG-01",
  name: "陶瓷保温杯",
  unit_price: 120,
  weight_kg: 0.45,
  volume_cm3: 1200,
  fragile: true,
};

function Field({
  label,
  ...props
}: ComponentProps<typeof ActionInput> & { label: string }) {
  return (
    <label className="eo-field">
      {label}
      <ActionInput required {...props} />
    </label>
  );
}

function BooleanField({
  name,
  label,
  value,
  labels,
}: {
  name: string;
  label: string;
  value: boolean;
  labels: [string, string];
}) {
  return (
    <label className="eo-field">
      {label}
      <ActionSelect name={name} defaultValue={String(value)}>
        <option value="true">{labels[0]}</option>
        <option value="false">{labels[1]}</option>
      </ActionSelect>
    </label>
  );
}

export function OutboundResourceForm({
  resource,
  label,
  item,
  warehouses,
  recoverySku,
  busy,
  onSave,
  onCancel,
}: {
  resource: OutboundResource;
  label: string;
  item?: EntityItem;
  warehouses: EntityItem[];
  recoverySku?: string;
  busy: boolean;
  onSave: (values: FormValues) => void;
  onCancel: () => void;
}) {
  const warehouse = item?.data ?? warehouseDefaults;
  const carrier = item?.data ?? carrierDefaults;
  const stock = item?.data ?? {
    ...stockDefaults,
    sku: recoverySku || stockDefaults.sku,
  };
  const defaultLocation: Location = {
    warehouse_code: warehouses[0]?.data.code ?? warehouseDefaults.code,
    available_qty: item ? 0 : 50,
    bin_location: item ? "" : "A-01-02",
  };
  const [locations, setLocations] = useState(() =>
    ((item?.data.warehouses ?? [defaultLocation]) as Location[]).map(
      (value, index) => ({ key: String(index), value }),
    ),
  );
  const [services, setServices] = useState(() =>
    (
      (item?.data.services ?? [
        {
          level: "express",
          transit_hours: 24,
          max_weight_kg: carrier.max_weight_kg,
        },
        {
          level: "standard",
          transit_hours: 48,
          max_weight_kg: carrier.max_weight_kg,
        },
      ]) as Service[]
    ).map((value, index) => ({ key: String(index), value })),
  );

  function save(form: HTMLFormElement) {
    const values = new FormData(form);
    const text = (name: string) => String(values.get(name) ?? "").trim();
    const number = (name: string) => Number(text(name));
    if (resource === "warehouse") {
      onSave({
        data: {
          code: text("code"),
          name: text("name"),
          province: text("province"),
          city: text("city"),
          active: text("active") === "true",
        },
        relations: item?.relations ?? {},
      });
    } else if (resource === "carrier") {
      onSave({
        data: {
          code: text("code"),
          name: text("name"),
          active: text("active") === "true",
          provinces: text("provinces")
            .split(/[,，]/)
            .map((part) => part.trim())
            .filter(Boolean),
          max_weight_kg: number("max_weight_kg"),
          services: services.map(({ key }) => ({
            level: text(`level-${key}`),
            transit_hours: number(`hours-${key}`),
            max_weight_kg: number(`service-weight-${key}`),
          })),
        },
        relations: item?.relations ?? {},
      });
    } else {
      const balances = locations.map(({ key }) => ({
        warehouse_code: text(`warehouse-${key}`),
        available_qty: number(`quantity-${key}`),
        bin_location: text(`bin-${key}`),
      }));
      const warehouseIds = new Set(
        balances
          .map(
            (entry) =>
              warehouses.find(
                (warehouse) => warehouse.data.code === entry.warehouse_code,
              )?.id,
          )
          .filter((id): id is string => !!id),
      );
      onSave({
        data: {
          sku: text("sku"),
          name: text("name"),
          unit_price: number("unit_price"),
          weight_kg: number("weight_kg"),
          volume_cm3: number("volume_cm3"),
          fragile: text("fragile") === "true",
          warehouses: balances,
        },
        relations: { ...item?.relations, warehouse: [...warehouseIds] },
      });
    }
  }

  return (
    <ActionForm
      className="eo-form eo-resource-editor"
      aria-label={`${item ? "编辑" : "新增"}${label}`}
      onSubmit={(event) => {
        event.preventDefault();
        save(event.currentTarget);
      }}
    >
      <h3 className="eo-field-wide">
        {item ? "编辑" : "新增"}
        {label}
      </h3>
      {resource === "warehouse" && (
        <>
          <Field
            label="仓库编码"
            name="code"
            defaultValue={warehouse.code}
            maxLength={32}
            readOnly={!!item}
          />
          <Field
            label="仓库名称"
            name="name"
            defaultValue={warehouse.name}
            maxLength={100}
          />
          <Field
            label="省份"
            name="province"
            defaultValue={warehouse.province}
            maxLength={64}
          />
          <Field
            label="城市"
            name="city"
            defaultValue={warehouse.city}
            maxLength={64}
          />
          <BooleanField
            label="状态"
            name="active"
            value={warehouse.active}
            labels={["启用", "停用"]}
          />
        </>
      )}
      {resource === "carrier" && (
        <>
          <Field
            label="承运商编码"
            name="code"
            defaultValue={carrier.code}
            maxLength={32}
            readOnly={!!item}
          />
          <Field
            label="承运商名称"
            name="name"
            defaultValue={carrier.name}
            maxLength={100}
          />
          <Field
            label="覆盖省份（逗号分隔）"
            name="provinces"
            defaultValue={carrier.provinces.join(",")}
          />
          <Field
            label="最大重量（kg）"
            name="max_weight_kg"
            type="number"
            min={0.01}
            step="any"
            defaultValue={carrier.max_weight_kg}
          />
          <BooleanField
            label="状态"
            name="active"
            value={carrier.active}
            labels={["启用", "停用"]}
          />
          <fieldset className="eo-field-wide eo-resource-fields">
            <legend>运输服务</legend>
            {services.map(({ key, value }, index) => (
              <div
                className="eo-form eo-resource-fields-row"
                key={key}
                role="group"
                aria-label={`运输服务 ${index + 1}`}
              >
                <label className="eo-field">
                  服务等级
                  <ActionSelect
                    name={`level-${key}`}
                    defaultValue={value.level}
                  >
                    <option value="standard">标准</option>
                    <option value="express">加急</option>
                  </ActionSelect>
                </label>
                <Field
                  label="时效（小时）"
                  name={`hours-${key}`}
                  type="number"
                  min={1}
                  max={720}
                  defaultValue={value.transit_hours}
                />
                <Field
                  label="服务重量上限（kg）"
                  name={`service-weight-${key}`}
                  type="number"
                  min={0.01}
                  step="any"
                  defaultValue={value.max_weight_kg}
                />
                <ActionButton
                  type="button"
                  disabled={busy || services.length < 2}
                  onClick={() =>
                    setServices((rows) => rows.filter((row) => row.key !== key))
                  }
                >
                  移除服务
                </ActionButton>
              </div>
            ))}
            <ActionButton
              type="button"
              disabled={busy || services.length >= 8}
              onClick={() =>
                setServices((rows) => [
                  ...rows,
                  {
                    key: crypto.randomUUID(),
                    value: {
                      level: "standard",
                      transit_hours: 48,
                      max_weight_kg: carrier.max_weight_kg,
                    },
                  },
                ])
              }
            >
              添加服务
            </ActionButton>
          </fieldset>
        </>
      )}
      {resource === "stockItem" && (
        <>
          <Field
            label="SKU 编码"
            name="sku"
            defaultValue={stock.sku}
            maxLength={64}
            readOnly={!!item}
          />
          <Field
            label="商品名称"
            name="name"
            defaultValue={stock.name}
            maxLength={120}
          />
          <Field
            label="单价（元）"
            name="unit_price"
            type="number"
            min={0}
            step="any"
            defaultValue={stock.unit_price}
          />
          <Field
            label="单件重量（kg）"
            name="weight_kg"
            type="number"
            min={0.01}
            step="any"
            defaultValue={stock.weight_kg}
          />
          <Field
            label="单件体积（cm³）"
            name="volume_cm3"
            type="number"
            min={0.01}
            step="any"
            defaultValue={stock.volume_cm3}
          />
          <BooleanField
            label="易碎品"
            name="fragile"
            value={stock.fragile}
            labels={["是", "否"]}
          />
          <fieldset className="eo-field-wide eo-resource-fields">
            <legend>库存与库位</legend>
            {locations.map(({ key, value }, index) => (
              <div
                className="eo-form eo-resource-fields-row"
                key={key}
                role="group"
                aria-label={`库存位置 ${index + 1}`}
              >
                <label className="eo-field">
                  关联仓库
                  <ActionSelect
                    name={`warehouse-${key}`}
                    defaultValue={value.warehouse_code}
                    required
                  >
                    {!warehouses.some(
                      (warehouse) =>
                        warehouse.data.code === value.warehouse_code,
                    ) && (
                      <option value={value.warehouse_code}>
                        {value.warehouse_code}（未关联）
                      </option>
                    )}
                    {warehouses.map((warehouse) => (
                      <option key={warehouse.id} value={warehouse.data.code}>
                        {warehouse.data.code} · {warehouse.data.name}
                      </option>
                    ))}
                  </ActionSelect>
                </label>
                <Field
                  label="可用库存"
                  name={`quantity-${key}`}
                  type="number"
                  min={0}
                  defaultValue={value.available_qty}
                />
                <Field
                  label="库位"
                  name={`bin-${key}`}
                  defaultValue={value.bin_location}
                  maxLength={64}
                />
                <ActionButton
                  type="button"
                  disabled={busy}
                  onClick={() =>
                    setLocations((rows) =>
                      rows.filter((row) => row.key !== key),
                    )
                  }
                >
                  移除库位
                </ActionButton>
              </div>
            ))}
            <ActionButton
              type="button"
              disabled={busy || locations.length >= 16}
              onClick={() =>
                setLocations((rows) => [
                  ...rows,
                  {
                    key: crypto.randomUUID(),
                    value: {
                      ...defaultLocation,
                      available_qty: 0,
                      bin_location: "",
                    },
                  },
                ])
              }
            >
              添加库位
            </ActionButton>
          </fieldset>
        </>
      )}
      <div className="eo-actions eo-field-wide">
        <ActionButton className="primary" type="submit" disabled={busy}>
          {item ? "保存修改" : `新增${label}`}
        </ActionButton>
        <ActionButton type="button" disabled={busy} onClick={onCancel}>
          取消
        </ActionButton>
      </div>
    </ActionForm>
  );
}
