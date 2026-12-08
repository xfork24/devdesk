import { useCallback, useEffect, useRef, useState } from "react";
import { ChevronRight } from "lucide-react";
import {
  ActionButton,
  ActionForm,
  ActionInput,
  ActionSelect,
  displayText,
  useDomain,
} from "@devdesk/web-sdk";
import { displayBeijingTime } from "./beijing-time";
import { FulfillmentDetail } from "./FulfillmentWorkbench";
import { OrderForm } from "./OrderForm";
import { OutboundShell } from "./OutboundShell";
import {
  CONTRIBUTIONS,
  ENTITY_TYPES,
  WORKFLOW_REFS,
  errorMessage,
  type EntityItem,
} from "./types";

const ordersPerPage = 20;
const relatedPerPage = 100;
type DispatchMode = "rust" | "agent";

type EntityPage = {
  records: EntityItem[];
  next_after?: string | null;
  filter_applied?: boolean;
};
type EntityFilter = {
  search?: { text: string; fields: string[] };
  related_to?: string[];
};
type ReadEntities = (
  type: string,
  limit: number,
  after: string | null,
  filter: EntityFilter | undefined,
  signal: AbortSignal,
) => Promise<EntityPage>;
type WorkflowActions = {
  selectedExecution: string;
  busy: boolean;
  open: (orderId: string, entityId: string, executionId: string) => void;
  start: (orderId: string, entity: EntityItem, workflowRef: string) => void;
};

async function relatedEntities(
  read: ReadEntities,
  type: string,
  ownerIds: string[],
  signal: AbortSignal,
) {
  const batches = [];
  for (let index = 0; index < ownerIds.length; index += relatedPerPage) {
    batches.push(ownerIds.slice(index, index + relatedPerPage));
  }
  const pages = await Promise.all(
    batches.map(async (related_to) => {
      const records = [];
      let after: string | null = null;
      do {
        const page = await read(
          type,
          relatedPerPage,
          after,
          { related_to },
          signal,
        );
        records.push(...page.records);
        after = page.next_after ?? null;
      } while (after);
      return records;
    }),
  );
  return [
    ...new Map(pages.flat().map((entity) => [entity.id, entity])).values(),
  ];
}

function WorkflowRow({
  orderId,
  entity,
  title,
  workflowRef,
  startLabel,
  reference,
  actions,
}: {
  orderId: string;
  entity: EntityItem;
  title: string;
  workflowRef: string;
  startLabel: string;
  reference?: string;
  actions: WorkflowActions;
}) {
  const last = entity.workflow?.last;
  const selected = !!last && actions.selectedExecution === last.id;
  return (
    <li className="eo-order-stage">
      <div className="eo-order-stage-top">
        {last ? (
          <ActionButton
            type="button"
            className="eo-workflow-select"
            aria-current={selected ? "true" : undefined}
            onClick={() => actions.open(orderId, entity.id, last.id)}
          >
            {title}
            <ChevronRight size={16} aria-hidden="true" />
          </ActionButton>
        ) : (
          <strong>{title}</strong>
        )}
        <span className="eo-status-badge">
          {displayText(last?.status || "待发起")}
        </span>
      </div>
      {reference && <span className="eo-meta">{displayText(reference)}</span>}
      {!entity.workflow?.active && last?.status !== "completed" && (
        <ActionButton
          type="button"
          disabled={actions.busy}
          onClick={() => actions.start(orderId, entity, workflowRef)}
        >
          {startLabel}
        </ActionButton>
      )}
    </li>
  );
}

function OrderWorkflows({
  order,
  read,
  refreshVersion,
  actions,
}: {
  order: EntityItem;
  read: ReadEntities;
  refreshVersion: number;
  actions: WorkflowActions;
}) {
  const [linked, setLinked] = useState<{
    sales: EntityItem[];
    shipments: EntityItem[];
    receipts: EntityItem[];
  }>();
  const [error, setError] = useState("");
  const orderId = order.id;

  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    void (async () => {
      const sales = await relatedEntities(
        read,
        ENTITY_TYPES.salesOrder,
        [orderId],
        signal,
      );
      const shipments = await relatedEntities(
        read,
        ENTITY_TYPES.shipment,
        sales.map(({ id }) => id),
        signal,
      );
      const receipts = await relatedEntities(
        read,
        ENTITY_TYPES.deliveryReceipt,
        shipments.map(({ id }) => id),
        signal,
      );
      if (!signal.aborted) {
        setLinked({ sales, shipments, receipts });
        setError("");
      }
    })().catch((failure) => {
      if (!signal.aborted) setError(errorMessage(failure));
    });
    return () => controller.abort();
  }, [orderId, read, refreshVersion]);

  return (
    <ul
      id={`eo-order-${order.id}`}
      className="eo-order-stages"
      aria-label={`订单 ${order.data.order_number} 的工作流`}
    >
      <WorkflowRow
        orderId={order.id}
        entity={order}
        title="下单流程"
        workflowRef={WORKFLOW_REFS.orderPlacement}
        startLabel="发起下单流程"
        actions={actions}
      />
      {error && (
        <li className="error" role="alert">
          {error}
        </li>
      )}
      {!linked && !error && (
        <li className="eo-meta" role="status">
          正在读取关联流程…
        </li>
      )}
      {linked && (
        <>
          {linked.sales.length === 0 && (
            <li className="eo-order-stage">
              <strong>库房处理流程</strong>
              <span className="eo-meta">等待生成销售订单</span>
            </li>
          )}
          {linked.sales.map((sale) => (
            <WorkflowRow
              key={sale.id}
              orderId={order.id}
              entity={sale}
              title="库房处理流程"
              workflowRef={WORKFLOW_REFS.warehouseOperations}
              startLabel="开始出库"
              reference={sale.data.sales_order_no}
              actions={actions}
            />
          ))}
          {linked.shipments.length === 0 && (
            <li className="eo-order-stage">
              <strong>配送流程</strong>
              <span className="eo-meta">等待生成发货单</span>
            </li>
          )}
          {linked.shipments.map((shipment) => (
            <WorkflowRow
              key={shipment.id}
              orderId={order.id}
              entity={shipment}
              title="配送流程"
              workflowRef={WORKFLOW_REFS.logisticsDelivery}
              startLabel="开始配送"
              reference={shipment.data.shipment_no}
              actions={actions}
            />
          ))}
          {linked.receipts.map((receipt) => (
            <li key={receipt.id} className="eo-order-stage eo-meta">
              <details className="eo-disclosure">
                <summary>
                  签收凭证 {displayText(receipt.data.receipt_no)} ·{" "}
                  {displayText(receipt.data.status)}
                </summary>
                <p>
                  运单 {displayText(receipt.data.waybill_no)} · 签收人{" "}
                  {displayText(receipt.data.signed_by)} ·{" "}
                  {displayBeijingTime(receipt.data.signed_at) ||
                    displayText(receipt.data.signed_at)}{" "}
                  （北京时间）
                </p>
              </details>
            </li>
          ))}
        </>
      )}
    </ul>
  );
}

function OrderList({
  read,
  keyword,
  orderId,
  refreshVersion,
  onSearch,
  onToggle,
  onDelete,
  dispatchMode,
  onDispatchModeChange,
  actions,
}: {
  read: ReadEntities;
  keyword: string;
  orderId?: string;
  refreshVersion: number;
  onSearch: (keyword: string) => void;
  onToggle: (orderId: string | null) => void;
  onDelete: (order: EntityItem) => void;
  dispatchMode: DispatchMode;
  onDispatchModeChange: (mode: DispatchMode) => void;
  actions: WorkflowActions;
}) {
  const [deleting, setDeleting] = useState<EntityItem>();
  const [position, setPosition] = useState({
    index: 0,
    cursors: [null] as (string | null)[],
  });
  const [result, setResult] = useState<{
    after: string | null;
    page?: EntityPage;
    error?: string;
  }>();
  const after = position.cursors[position.index];
  const current = result?.after === after ? result : undefined;

  useEffect(() => {
    const controller = new AbortController();
    const filter = keyword
      ? { search: { text: keyword, fields: ["order_number", "customer_name"] } }
      : undefined;
    void read(
      ENTITY_TYPES.order,
      ordersPerPage,
      after,
      filter,
      controller.signal,
    )
      .then((page) => {
        if (controller.signal.aborted) return;
        if (page.records.length === 0 && position.index > 0) {
          setPosition((old) => ({ ...old, index: old.index - 1 }));
        } else {
          setResult({ after, page });
        }
      })
      .catch((failure) => {
        if (!controller.signal.aborted)
          setResult({ after, error: errorMessage(failure) });
      });
    return () => controller.abort();
  }, [after, keyword, position.index, read, refreshVersion]);

  return (
    <section className="eo-card eo-orders-panel" aria-label="订单列表">
      <div className="eo-card-header">
        <h2>订单列表</h2>
        <label className="eo-actions">
          新流程调度
          <ActionSelect
            value={dispatchMode}
            disabled={actions.busy}
            onChange={(event) =>
              onDispatchModeChange(
                event.target.value === "agent" ? "agent" : "rust",
              )
            }
          >
            <option value="rust">自动调度</option>
            <option value="agent">出库流程经理</option>
          </ActionSelect>
        </label>
      </div>
      <ActionForm
        className="eo-order-search"
        aria-label="查询订单"
        onSubmit={(event) => {
          event.preventDefault();
          const text = String(
            new FormData(event.currentTarget).get("order_search") ?? "",
          ).trim();
          setDeleting(undefined);
          setPosition({ index: 0, cursors: [null] });
          onSearch(text);
        }}
      >
        <ActionInput
          type="search"
          name="order_search"
          aria-label="订单号或客户姓名"
          placeholder="订单号或客户姓名"
          defaultValue={keyword}
          maxLength={100}
        />
        <ActionButton type="submit">查询</ActionButton>
        {keyword && (
          <ActionButton type="button" onClick={() => onSearch("")}>
            清除
          </ActionButton>
        )}
      </ActionForm>
      {current?.error && (
        <p className="error" role="alert">
          {current.error}
        </p>
      )}
      {!current && <p role="status">正在加载订单…</p>}
      {current?.page?.records.length === 0 && (
        <p className="eo-empty">
          {keyword ? "没有符合查询条件的订单。" : "暂无订单。"}
        </p>
      )}
      <ul className="eo-list">
        {current?.page?.records.map((order) => {
          const expanded = orderId === order.id;
          const number = displayText(order.data.order_number);
          const hasWorkflow = order.workflow?.active || !!order.workflow?.last;
          return (
            <li key={order.id} className="eo-order">
              <div className="eo-order-heading">
                <ActionButton
                  type="button"
                  className="eo-order-toggle"
                  aria-expanded={expanded}
                  aria-controls={`eo-order-${order.id}`}
                  onClick={() => onToggle(expanded ? null : order.id)}
                >
                  <ChevronRight size={17} aria-hidden="true" />
                  <strong>{number}</strong>
                </ActionButton>
                <span className="eo-meta">
                  {displayText(order.data.customer_name)} · ¥
                  {displayText(order.data.total_amount)}
                </span>
                {hasWorkflow ? (
                  expanded && (
                    <span className="eo-meta">
                      已有履约记录，无法删除订单。
                    </span>
                  )
                ) : deleting?.id === order.id ? (
                  <div
                    className="eo-actions eo-order-actions"
                    role="group"
                    aria-label={`删除订单 ${number}`}
                  >
                    <span>确认删除订单 {number}？</span>
                    <ActionButton
                      type="button"
                      className="danger"
                      disabled={actions.busy}
                      onClick={() => {
                        onDelete(deleting);
                        setDeleting(undefined);
                      }}
                    >
                      确认删除
                    </ActionButton>
                    <ActionButton
                      type="button"
                      onClick={() => setDeleting(undefined)}
                    >
                      取消
                    </ActionButton>
                  </div>
                ) : (
                  <div className="eo-actions eo-order-actions">
                    <ActionButton
                      type="button"
                      aria-label={`删除订单 ${number}`}
                      disabled={actions.busy}
                      onClick={() => setDeleting(order)}
                    >
                      删除订单
                    </ActionButton>
                  </div>
                )}
              </div>
              {expanded ? (
                <OrderWorkflows
                  order={order}
                  read={read}
                  refreshVersion={refreshVersion}
                  actions={actions}
                />
              ) : (
                <div id={`eo-order-${order.id}`} hidden />
              )}
            </li>
          );
        })}
      </ul>
      <nav className="eo-orders-pagination" aria-label="订单分页">
        <ActionButton
          type="button"
          disabled={position.index === 0}
          onClick={() =>
            setPosition((old) => ({ ...old, index: old.index - 1 }))
          }
        >
          上一页
        </ActionButton>
        <span aria-live="polite">第 {position.index + 1} 页</span>
        <ActionButton
          type="button"
          disabled={!current?.page?.next_after}
          onClick={() => {
            const next = current?.page?.next_after;
            if (next)
              setPosition((old) => ({
                index: old.index + 1,
                cursors: [...old.cursors.slice(0, old.index + 1), next],
              }));
          }}
        >
          下一页
        </ActionButton>
      </nav>
    </section>
  );
}

export function FulfillmentWorkbenchPage() {
  const { epoch, events, project, request, route } = useDomain();
  const detailPanel = useRef<HTMLElement>(null);
  const currentRoute = useRef(route);
  const [refreshVersion, setRefreshVersion] = useState(0);
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [dispatchMode, setDispatchMode] = useState<DispatchMode>("rust");
  const {
    order_id: orderId,
    order_search: keyword = "",
    entity_id: entityId = "",
    execution_id: executionId = "",
  } = route.params;

  useEffect(() => {
    currentRoute.current = route;
  }, [route]);

  const read = useCallback<ReadEntities>(
    async (type, limit, after, filter, signal) => {
      const page: EntityPage = await request(
        "query.domain.entities",
        {
          epoch,
          project_id: project.id,
          types: [type],
          limit,
          after,
          ...(filter ? { filter } : {}),
        },
        { fresh: true, signal },
      );
      if (filter && page.filter_applied !== true)
        throw new Error("请更新 DevDesk Host 后查询订单或加载关联流程。");
      return page;
    },
    [epoch, project.id, request],
  );

  useEffect(() => {
    if (!project.id) return;
    const source = events(project.id);
    let pending: number | undefined;
    source.onmessage = () => {
      if (pending !== undefined) return;
      pending = window.setTimeout(() => {
        pending = undefined;
        setRefreshVersion((version) => version + 1);
      }, 180);
    };
    return () => {
      source.close();
      window.clearTimeout(pending);
    };
  }, [events, project.id]);

  function open(orderId: string, entityId: string, executionId: string) {
    route.push({
      order_id: orderId,
      entity_id: entityId,
      execution_id: executionId,
    });
    const panel = detailPanel.current;
    const top = panel?.getBoundingClientRect().top;
    if (top !== undefined && (top < 0 || top >= window.innerHeight)) {
      panel?.scrollIntoView({ block: "start" });
    }
  }

  async function start(
    orderId: string,
    entity: EntityItem,
    workflowRef: string,
  ) {
    setBusy(true);
    setError("");
    setNotice("");
    try {
      const started = await request("domain.workflow.start", {
        epoch,
        project_id: project.id,
        entity_id: entity.id,
        expected_revision: entity.revision,
        workflow_ref: workflowRef,
        command_id: crypto.randomUUID(),
        mode: dispatchMode,
      });
      open(orderId, entity.id, String(started.execution_id));
      setRefreshVersion((version) => version + 1);
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  async function deleteOrder(order: EntityItem) {
    setBusy(true);
    setError("");
    setNotice("");
    try {
      await request("domain.entity.delete", {
        epoch,
        project_id: project.id,
        entity_id: order.id,
        expected_revision: order.revision,
        command_id: crypto.randomUUID(),
      });
      if (currentRoute.current.params.order_id === order.id) {
        currentRoute.current.replace({ order_id: null });
      }
      setNotice(`已删除订单 ${displayText(order.data.order_number)}`);
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setRefreshVersion((version) => version + 1);
      setBusy(false);
    }
  }

  return (
    <OutboundShell active={CONTRIBUTIONS.fulfillment} title="履约工作台">
      {notice && <p role="status">{notice}</p>}
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      <OrderForm
        onCreated={(id, number) => {
          route.replace({
            order_search: number,
            order_id: id,
            entity_id: null,
            execution_id: null,
          });
          setNotice(`已录入订单 ${number}`);
          setRefreshVersion((version) => version + 1);
        }}
      />
      <div className="eo-fulfillment-content">
        <div className="eo-fulfillment-columns">
          <OrderList
            key={keyword}
            keyword={keyword}
            orderId={orderId}
            read={read}
            refreshVersion={refreshVersion}
            onSearch={(value) => route.replace({ order_search: value || null })}
            onToggle={(id) => route.replace({ order_id: id })}
            onDelete={(order) => void deleteOrder(order)}
            dispatchMode={dispatchMode}
            onDispatchModeChange={setDispatchMode}
            actions={{
              busy,
              selectedExecution: executionId,
              open,
              start: (...args) => void start(...args),
            }}
          />
          <section
            ref={detailPanel}
            className="eo-fulfillment-detail"
            aria-label="流程详情"
          >
            {executionId ? (
              <FulfillmentDetail
                key={`${entityId}:${executionId}`}
                entityId={entityId}
                executionId={executionId}
                refreshVersion={refreshVersion}
              />
            ) : (
              <section className="eo-card">
                <h2>流程详情</h2>
                <p className="eo-empty">展开订单，选择其中的工作流查看详情。</p>
              </section>
            )}
          </section>
        </div>
      </div>
    </OutboundShell>
  );
}
