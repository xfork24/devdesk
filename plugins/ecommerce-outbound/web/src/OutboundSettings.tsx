import { useCallback, useEffect, useState } from "react";
import {
  ActionButton,
  DomainProjectActions,
  useDomain,
  type Row,
} from "@devdesk/web-sdk";
import {
  OutboundResourceForm,
  type OutboundResource,
} from "./OutboundResourceForm";
import { OutboundShell } from "./OutboundShell";
import {
  CONTRIBUTIONS,
  ENTITY_TYPES,
  errorMessage,
  type EntityItem,
} from "./types";

const resourceLabels = {
  warehouse: "仓库",
  carrier: "承运商",
  stockItem: "库存商品",
} satisfies Record<OutboundResource, string>;
const resourceTabs: OutboundResource[] = ["warehouse", "carrier", "stockItem"];
const tabId = (resource: OutboundResource) => `eo-resource-tab-${resource}`;

function resourceCode(item: EntityItem) {
  return String(item.data.code ?? item.data.sku);
}

function resourceSummary(resource: OutboundResource, item: EntityItem) {
  const { data } = item;
  if (resource === "stockItem") {
    const locations = data.warehouses as {
      warehouse_code: string;
      available_qty: number;
    }[];
    return (
      locations
        .map((entry) => `${entry.warehouse_code} · 可用 ${entry.available_qty}`)
        .join("、") || "未设置库存"
    );
  }
  const status = data.active ? "启用" : "停用";
  return resource === "warehouse"
    ? `${data.province} ${data.city} · ${status}`
    : `${data.provinces.join("、")} · 最大 ${data.max_weight_kg} kg · ${status}`;
}

function ResourceList({
  resource,
  recoverySku,
}: {
  resource: OutboundResource;
  recoverySku?: string;
}) {
  const { epoch, project, request } = useDomain();
  const [records, setRecords] = useState<EntityItem[]>([]);
  const [warehouses, setWarehouses] = useState<EntityItem[]>([]);
  const [editor, setEditor] = useState<EntityItem | "new">();
  const [deleting, setDeleting] = useState<EntityItem>();
  const [ready, setReady] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");
  const label = resourceLabels[resource];

  const fetchResources = useCallback(
    async (type: OutboundResource, signal?: AbortSignal) => {
      const all: EntityItem[] = [];
      let after: string | undefined;
      do {
        const page = await request(
          "query.domain.entities",
          {
            epoch,
            project_id: project.id,
            types: [ENTITY_TYPES[type]],
            limit: 100,
            after,
          },
          { fresh: true, signal },
        );
        all.push(...page.records);
        after = page.next_after ?? undefined;
      } while (after);
      return all.sort((a, b) => resourceCode(a).localeCompare(resourceCode(b)));
    },
    [epoch, project.id, request],
  );

  useEffect(() => {
    const controller = new AbortController();
    void Promise.all([
      fetchResources(resource, controller.signal),
      resource === "stockItem"
        ? fetchResources("warehouse", controller.signal)
        : Promise.resolve([]),
    ])
      .then(([items, choices]) => {
        if (controller.signal.aborted) return;
        setRecords(items);
        setWarehouses(choices);
        setReady(true);
      })
      .catch((failure) => {
        if (!controller.signal.aborted) setError(errorMessage(failure));
      });
    return () => controller.abort();
  }, [fetchResources, resource]);

  async function save({
    data,
    relations,
  }: {
    data: Row;
    relations: Record<string, string[]>;
  }) {
    if (!editor) return;
    const item = editor === "new" ? undefined : editor;
    const code = String(data.code ?? data.sku);
    setMessage("");
    if (!item && records.some((row) => resourceCode(row) === code)) {
      setError(`编码 ${code} 已存在。`);
      return;
    }
    setBusy(true);
    setError("");
    try {
      const result: EntityItem = await request("domain.entity.put", {
        epoch,
        project_id: project.id,
        entity_id: item?.id ?? crypto.randomUUID(),
        expected_revision: item?.revision ?? 0,
        type_ref: ENTITY_TYPES[resource],
        command_id: crypto.randomUUID(),
        relations,
        data,
      });
      setRecords((current) =>
        [...current.filter((row) => row.id !== result.id), result].sort(
          (a, b) => resourceCode(a).localeCompare(resourceCode(b)),
        ),
      );
      setEditor(undefined);
      setMessage(`已保存${label} ${code}`);
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  async function remove(item: EntityItem) {
    setBusy(true);
    setError("");
    setMessage("");
    try {
      if (resource === "warehouse") {
        const stock = await fetchResources("stockItem");
        const code = resourceCode(item);
        const unbound = stock.find(
          (row) =>
            !row.relations?.warehouse?.includes(item.id) &&
            row.data.warehouses.some(
              (entry: { warehouse_code: string }) =>
                entry.warehouse_code === code,
            ),
        );
        if (unbound) {
          throw new Error(
            `库存商品 ${resourceCode(unbound)} 仍使用仓库 ${code}，请先调整该商品的库位。`,
          );
        }
      }
      await request("domain.entity.delete", {
        epoch,
        project_id: project.id,
        entity_id: item.id,
        expected_revision: item.revision,
        command_id: crypto.randomUUID(),
      });
      setRecords((current) => current.filter((row) => row.id !== item.id));
      if (editor !== "new" && editor?.id === item.id) setEditor(undefined);
      setDeleting(undefined);
      setMessage(`已删除${label} ${resourceCode(item)}`);
    } catch (failure) {
      setError(errorMessage(failure));
      setDeleting(undefined);
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <div className="eo-card-header">
        <h2>{label}</h2>
        <ActionButton
          type="button"
          className="primary"
          disabled={!ready || busy || editor === "new"}
          onClick={() => {
            setEditor("new");
            setDeleting(undefined);
            setError("");
            setMessage("");
          }}
        >
          新增{label}
        </ActionButton>
      </div>
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      {message && <p role="status">{message}</p>}
      {editor && (
        <OutboundResourceForm
          key={editor === "new" ? editor : editor.id}
          resource={resource}
          label={label}
          item={editor === "new" ? undefined : editor}
          warehouses={warehouses}
          recoverySku={recoverySku}
          busy={busy}
          onSave={(values) => void save(values)}
          onCancel={() => {
            setEditor(undefined);
            setError("");
          }}
        />
      )}
      {ready && records.length === 0 && <p className="eo-meta">暂无{label}</p>}
      {!ready && !error && <p role="status">正在加载…</p>}
      {records.length > 0 && (
        <ul className="eo-resource-list" aria-label={`${label}列表`}>
          {records.map((item) => {
            const code = resourceCode(item);
            return (
              <li
                className="eo-resource-row"
                key={item.id}
                data-recovery={code === recoverySku ? "true" : undefined}
              >
                <div className="eo-resource-summary">
                  <strong>{item.data.name}</strong>
                  <span className="eo-meta">
                    {code} · {resourceSummary(resource, item)}
                  </span>
                </div>
                {deleting?.id === item.id ? (
                  <div
                    className="eo-actions"
                    role="group"
                    aria-label={`删除 ${code}`}
                  >
                    <span>删除 {item.data.name}？</span>
                    <ActionButton
                      type="button"
                      className="danger"
                      disabled={busy}
                      onClick={() => void remove(item)}
                    >
                      确认删除
                    </ActionButton>
                    <ActionButton
                      type="button"
                      disabled={busy}
                      onClick={() => setDeleting(undefined)}
                    >
                      取消
                    </ActionButton>
                  </div>
                ) : (
                  <div className="eo-actions">
                    <ActionButton
                      type="button"
                      disabled={
                        busy || (editor !== "new" && editor?.id === item.id)
                      }
                      onClick={() => {
                        setEditor(item);
                        setDeleting(undefined);
                        setError("");
                        setMessage("");
                      }}
                    >
                      编辑
                    </ActionButton>
                    <ActionButton
                      type="button"
                      disabled={busy}
                      onClick={() => {
                        setDeleting(item);
                        setError("");
                        setMessage("");
                      }}
                    >
                      删除
                    </ActionButton>
                  </div>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </>
  );
}

export function OutboundSettingsPage() {
  const { navigate, project, route } = useDomain();
  const {
    entity_id: entityId,
    execution_id: executionId,
    order_id: orderId,
    order_search: orderSearch,
    sku: recoverySku,
  } = route.params;
  const selected =
    resourceTabs.find((resource) => resource === route.params.resource) ??
    (executionId ? "stockItem" : "warehouse");

  return (
    <OutboundShell active={CONTRIBUTIONS.settings} title="履约设置">
      {project.id && (
        <>
          <section className="eo-card" aria-label="店铺项目操作">
            <h2>店铺项目操作</h2>
            <DomainProjectActions />
          </section>
          <div
            className="eo-card eo-resource-tabs"
            role="tablist"
            aria-label="履约资源"
          >
            {resourceTabs.map((resource, index) => (
              <ActionButton
                key={resource}
                id={tabId(resource)}
                role="tab"
                type="button"
                aria-controls={`eo-resource-panel-${resource}`}
                aria-selected={selected === resource}
                tabIndex={selected === resource ? 0 : -1}
                onClick={() => route.replace({ resource })}
                onKeyDown={(event) => {
                  const next =
                    event.key === "Home"
                      ? resourceTabs[0]
                      : event.key === "End"
                        ? resourceTabs[resourceTabs.length - 1]
                        : event.key === "ArrowRight"
                          ? resourceTabs[(index + 1) % resourceTabs.length]
                          : event.key === "ArrowLeft"
                            ? resourceTabs[
                                (index + resourceTabs.length - 1) %
                                  resourceTabs.length
                              ]
                            : undefined;
                  if (!next) return;
                  event.preventDefault();
                  route.replace({ resource: next });
                  document.getElementById(tabId(next))?.focus();
                }}
              >
                {resourceLabels[resource]}
              </ActionButton>
            ))}
          </div>
          <section
            className="eo-card"
            role="tabpanel"
            aria-labelledby={tabId(selected)}
            id={`eo-resource-panel-${selected}`}
          >
            {executionId && (
              <div className="eo-actions">
                {recoverySku && <span>订单所用 SKU：{recoverySku}</span>}
                <ActionButton
                  type="button"
                  onClick={() =>
                    navigate({
                      view: CONTRIBUTIONS.fulfillment,
                      params: {
                        execution_id: executionId,
                        ...(entityId ? { entity_id: entityId } : {}),
                        ...(orderId ? { order_id: orderId } : {}),
                        ...(orderSearch ? { order_search: orderSearch } : {}),
                      },
                    })
                  }
                >
                  返回履约工作台
                </ActionButton>
              </div>
            )}
            <ResourceList
              key={`${project.id}:${selected}`}
              resource={selected}
              recoverySku={selected === "stockItem" ? recoverySku : undefined}
            />
          </section>
        </>
      )}
    </OutboundShell>
  );
}
