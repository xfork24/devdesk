import { useCallback, useEffect, useMemo, useState } from "react";
import {
  ActionButton,
  ActionForm,
  ActionInput,
  ActionSelect,
  DomainProjectActions,
  DomainStorageSection,
  displayText,
  useDomain,
} from "@devdesk/web-sdk";
import { ConfigurationPage, ConfigurationScope } from "@devdesk/web-kit";
import { OutboundShell } from "./OutboundShell";
import {
  CONTRIBUTIONS,
  ENTITY_TYPES,
  errorMessage,
  type EntityItem,
} from "./types";

export function OutboundSettingsPage() {
  const { epoch, project, request } = useDomain();
  const [warehouses, setWarehouses] = useState<EntityItem[]>([]);
  const [carriers, setCarriers] = useState<EntityItem[]>([]);
  const [stockItems, setStockItems] = useState<EntityItem[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [statusMessage, setStatusMessage] = useState("");

  // Warehouse form
  const [whCode, setWhCode] = useState("WH-HZ-01");
  const [whName, setWhName] = useState("杭州一号仓");
  const [whProvince, setWhProvince] = useState("浙江省");
  const [whCity, setWhCity] = useState("杭州市");

  // Carrier form
  const [caCode, setCaCode] = useState("SF-EXP");
  const [caName, setCaName] = useState("顺丰速运");
  const [caProvinces, setCaProvinces] = useState("浙江省,江苏省,上海市");
  const [caMaxWeight, setCaMaxWeight] = useState("50");
  const [caExpressHours, setCaExpressHours] = useState("24");

  // Stock item form
  const [sku, setSku] = useState("SKU-MUG-01");
  const [skuName, setSkuName] = useState("陶瓷保温杯");
  const [skuPrice, setSkuPrice] = useState("120");
  const [skuWeight, setSkuWeight] = useState("0.45");
  const [skuVolume, setSkuVolume] = useState("1200");
  const [skuFragile, setSkuFragile] = useState("true");
  const [skuWarehouseId, setSkuWarehouseId] = useState("");
  const [skuQty, setSkuQty] = useState("50");
  const [skuBin, setSkuBin] = useState("A-01-02");

  const configScope = useMemo(
    () => ({
      request,
      storageNamespace: "ecommerce-outbound",
      project: project.id ? { id: project.id } : undefined,
    }),
    [project.id, request],
  );

  const loadMasterData = useCallback(async () => {
    if (!project.id) {
      setWarehouses([]);
      setCarriers([]);
      setStockItems([]);
      return;
    }
    setError("");
    try {
      const result = await request(
        "query.domain.entities",
        {
          epoch,
          project_id: project.id,
          types: [
            ENTITY_TYPES.warehouse,
            ENTITY_TYPES.carrier,
            ENTITY_TYPES.stockItem,
          ],
          limit: 100,
        },
        { fresh: true },
      );
      const list: EntityItem[] = Array.isArray(result?.records)
        ? result.records
        : [];
      const whs = list.filter(
        (item) => item.type_ref === ENTITY_TYPES.warehouse,
      );
      setWarehouses(whs);
      setCarriers(
        list.filter((item) => item.type_ref === ENTITY_TYPES.carrier),
      );
      setStockItems(
        list.filter((item) => item.type_ref === ENTITY_TYPES.stockItem),
      );
      if (whs.length > 0 && !skuWarehouseId) {
        setSkuWarehouseId(whs[0].id);
      }
    } catch (failure) {
      setError(errorMessage(failure));
    }
  }, [epoch, project.id, request, skuWarehouseId]);

  useEffect(() => {
    void loadMasterData();
  }, [loadMasterData]);

  async function saveWarehouse() {
    if (!project.id) return;
    setBusy(true);
    setError("");
    setStatusMessage("");
    try {
      await request("domain.entity.put", {
        epoch,
        project_id: project.id,
        entity_id: crypto.randomUUID(),
        type_ref: ENTITY_TYPES.warehouse,
        command_id: crypto.randomUUID(),
        expected_revision: 0,
        data: {
          code: whCode.trim(),
          name: whName.trim(),
          province: whProvince.trim(),
          city: whCity.trim(),
          active: true,
        },
      });
      setStatusMessage(`已保存仓库 ${whCode.trim()}`);
      await loadMasterData();
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  async function saveCarrier() {
    if (!project.id) return;
    setBusy(true);
    setError("");
    setStatusMessage("");
    try {
      const provinces = caProvinces
        .split(/[,，]/)
        .map((part) => part.trim())
        .filter(Boolean);
      const maxWeight = Number(caMaxWeight);
      const expressHours = Number.parseInt(caExpressHours, 10);
      await request("domain.entity.put", {
        epoch,
        project_id: project.id,
        entity_id: crypto.randomUUID(),
        type_ref: ENTITY_TYPES.carrier,
        command_id: crypto.randomUUID(),
        expected_revision: 0,
        data: {
          code: caCode.trim(),
          name: caName.trim(),
          active: true,
          provinces,
          max_weight_kg: maxWeight,
          services: [
            {
              level: "express",
              transit_hours: expressHours,
              max_weight_kg: maxWeight,
            },
            {
              level: "standard",
              transit_hours: expressHours * 2,
              max_weight_kg: maxWeight,
            },
          ],
        },
      });
      setStatusMessage(`已保存承运商 ${caCode.trim()}`);
      await loadMasterData();
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  async function saveStockItem() {
    if (!project.id) return;
    const selectedWh = warehouses.find((wh) => wh.id === skuWarehouseId);
    const warehouseCode = selectedWh
      ? String(selectedWh.data.code)
      : whCode.trim();
    setBusy(true);
    setError("");
    setStatusMessage("");
    try {
      await request("domain.entity.put", {
        epoch,
        project_id: project.id,
        entity_id: crypto.randomUUID(),
        type_ref: ENTITY_TYPES.stockItem,
        command_id: crypto.randomUUID(),
        expected_revision: 0,
        relations: selectedWh ? { warehouse: [selectedWh.id] } : {},
        data: {
          sku: sku.trim(),
          name: skuName.trim(),
          unit_price: Number(skuPrice),
          weight_kg: Number(skuWeight),
          volume_cm3: Number(skuVolume),
          fragile: skuFragile === "true",
          warehouses: [
            {
              warehouse_code: warehouseCode,
              available_qty: Number.parseInt(skuQty, 10),
              bin_location: skuBin.trim(),
            },
          ],
        },
      });
      setStatusMessage(`已保存库存商品 ${sku.trim()}`);
      await loadMasterData();
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  return (
    <OutboundShell
      active={CONTRIBUTIONS.settings}
      title="出库设置"
      subtitle="维护仓库、承运商、库存商品，以及领域数据目录与项目生命周期。"
    >
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      {statusMessage && <p role="status">{statusMessage}</p>}

      <section className="eo-card" aria-label="领域数据目录与项目操作">
        <div className="eo-card-header">
          <h2>数据目录与项目操作</h2>
          <DomainProjectActions />
        </div>
        <DomainStorageSection />
      </section>

      {project.id && (
        <div className="eo-grid">
          <section className="eo-card" aria-label="仓库设置">
            <div className="eo-card-header">
              <h2>仓库</h2>
              <span className="eo-count">{warehouses.length}</span>
            </div>
            <ActionForm
              className="eo-form"
              onSubmit={(event) => {
                event.preventDefault();
                void saveWarehouse();
              }}
            >
              <label className="eo-field">
                仓库编码
                <ActionInput
                  value={whCode}
                  onChange={(event) => setWhCode(event.target.value)}
                  required
                />
              </label>
              <label className="eo-field">
                仓库名称
                <ActionInput
                  value={whName}
                  onChange={(event) => setWhName(event.target.value)}
                  required
                />
              </label>
              <label className="eo-field">
                省份
                <ActionInput
                  value={whProvince}
                  onChange={(event) => setWhProvince(event.target.value)}
                  required
                />
              </label>
              <label className="eo-field">
                城市
                <ActionInput
                  value={whCity}
                  onChange={(event) => setWhCity(event.target.value)}
                  required
                />
              </label>
              <div className="eo-field eo-field-wide">
                <ActionButton type="submit" disabled={busy}>
                  新增仓库
                </ActionButton>
              </div>
            </ActionForm>
            <ul className="eo-list">
              {warehouses.map((wh) => (
                <li className="eo-row" key={wh.id}>
                  <strong>
                    {displayText(wh.data.code)} · {displayText(wh.data.name)}
                  </strong>
                  <span className="eo-meta">
                    {displayText(wh.data.province)} {displayText(wh.data.city)}
                  </span>
                </li>
              ))}
            </ul>
          </section>

          <section className="eo-card" aria-label="承运商设置">
            <div className="eo-card-header">
              <h2>承运商</h2>
              <span className="eo-count">{carriers.length}</span>
            </div>
            <ActionForm
              className="eo-form"
              onSubmit={(event) => {
                event.preventDefault();
                void saveCarrier();
              }}
            >
              <label className="eo-field">
                承运商编码
                <ActionInput
                  value={caCode}
                  onChange={(event) => setCaCode(event.target.value)}
                  required
                />
              </label>
              <label className="eo-field">
                承运商名称
                <ActionInput
                  value={caName}
                  onChange={(event) => setCaName(event.target.value)}
                  required
                />
              </label>
              <label className="eo-field eo-field-wide">
                覆盖省份（逗号分隔）
                <ActionInput
                  value={caProvinces}
                  onChange={(event) => setCaProvinces(event.target.value)}
                  required
                />
              </label>
              <label className="eo-field">
                最大重量（kg）
                <ActionInput
                  type="number"
                  min={1}
                  value={caMaxWeight}
                  onChange={(event) => setCaMaxWeight(event.target.value)}
                  required
                />
              </label>
              <label className="eo-field">
                加急时效（小时）
                <ActionInput
                  type="number"
                  min={1}
                  value={caExpressHours}
                  onChange={(event) => setCaExpressHours(event.target.value)}
                  required
                />
              </label>
              <div className="eo-field eo-field-wide">
                <ActionButton type="submit" disabled={busy}>
                  新增承运商
                </ActionButton>
              </div>
            </ActionForm>
            <ul className="eo-list">
              {carriers.map((carrier) => (
                <li className="eo-row" key={carrier.id}>
                  <strong>
                    {displayText(carrier.data.code)} ·{" "}
                    {displayText(carrier.data.name)}
                  </strong>
                  <span className="eo-meta">
                    覆盖{" "}
                    {Array.isArray(carrier.data.provinces)
                      ? carrier.data.provinces.join("、")
                      : ""}{" "}
                    · 上限 {displayText(carrier.data.max_weight_kg)} kg
                  </span>
                </li>
              ))}
            </ul>
          </section>

          <section className="eo-card" aria-label="库存商品设置">
            <div className="eo-card-header">
              <h2>库存商品</h2>
              <span className="eo-count">{stockItems.length}</span>
            </div>
            <ActionForm
              className="eo-form"
              onSubmit={(event) => {
                event.preventDefault();
                void saveStockItem();
              }}
            >
              <label className="eo-field">
                SKU 编码
                <ActionInput
                  value={sku}
                  onChange={(event) => setSku(event.target.value)}
                  required
                />
              </label>
              <label className="eo-field">
                商品名称
                <ActionInput
                  value={skuName}
                  onChange={(event) => setSkuName(event.target.value)}
                  required
                />
              </label>
              <label className="eo-field">
                单价（元）
                <ActionInput
                  type="number"
                  min={0}
                  step="0.01"
                  value={skuPrice}
                  onChange={(event) => setSkuPrice(event.target.value)}
                  required
                />
              </label>
              <label className="eo-field">
                单件重量（kg）
                <ActionInput
                  type="number"
                  min={0.01}
                  step="0.01"
                  value={skuWeight}
                  onChange={(event) => setSkuWeight(event.target.value)}
                  required
                />
              </label>
              <label className="eo-field">
                单件体积（cm³）
                <ActionInput
                  type="number"
                  min={1}
                  value={skuVolume}
                  onChange={(event) => setSkuVolume(event.target.value)}
                  required
                />
              </label>
              <label className="eo-field">
                易碎品
                <ActionSelect
                  value={skuFragile}
                  onChange={(event) => setSkuFragile(event.target.value)}
                >
                  <option value="true">是（单独封装）</option>
                  <option value="false">否</option>
                </ActionSelect>
              </label>
              <label className="eo-field">
                关联仓库
                <ActionSelect
                  value={skuWarehouseId}
                  onChange={(event) => setSkuWarehouseId(event.target.value)}
                >
                  <option value="">不绑定仓库对象</option>
                  {warehouses.map((wh) => (
                    <option key={wh.id} value={wh.id}>
                      {displayText(wh.data.code)} · {displayText(wh.data.name)}
                    </option>
                  ))}
                </ActionSelect>
              </label>
              <label className="eo-field">
                可用库存
                <ActionInput
                  type="number"
                  min={0}
                  value={skuQty}
                  onChange={(event) => setSkuQty(event.target.value)}
                  required
                />
              </label>
              <label className="eo-field">
                库位
                <ActionInput
                  value={skuBin}
                  onChange={(event) => setSkuBin(event.target.value)}
                  required
                />
              </label>
              <div className="eo-field eo-field-wide">
                <ActionButton type="submit" disabled={busy}>
                  新增库存商品
                </ActionButton>
              </div>
            </ActionForm>
            <ul className="eo-list">
              {stockItems.map((item) => (
                <li className="eo-row" key={item.id}>
                  <strong>
                    {displayText(item.data.sku)} · {displayText(item.data.name)}
                  </strong>
                  <span className="eo-meta">
                    ¥{displayText(item.data.unit_price)} ·{" "}
                    {displayText(item.data.weight_kg)} kg ·{" "}
                    {item.data.fragile ? "易碎" : "常规"}
                  </span>
                </li>
              ))}
            </ul>
          </section>
        </div>
      )}

      <section className="eo-card" aria-label="领域流程与规范配置">
        <h2>领域流程与规范配置</h2>
        <ConfigurationScope.Provider value={configScope}>
          <ConfigurationPage
            group="processes"
            request={request}
            project={project.id ? { id: project.id } : undefined}
            installations={[]}
            refresh={loadMasterData}
          />
        </ConfigurationScope.Provider>
      </section>
    </OutboundShell>
  );
}
