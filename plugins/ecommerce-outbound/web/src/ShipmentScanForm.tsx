import { useEffect, useState } from "react";
import {
  ActionButton,
  ActionForm,
  ActionInput,
  ActionSelect,
  type Row,
} from "@devdesk/web-sdk";

const scanStatuses = {
  picked_up: "已揽收",
  in_transit: "在途",
  arrived_hub: "到达分拨中心",
  out_for_delivery: "派送中",
  signed: "已签收",
  refused: "已拒收",
  exception: "异常",
  damaged: "已破损",
  lost: "已丢失",
  address_issue: "地址异常",
  delayed: "延误",
} as const;
const receiptStatuses = new Set(["signed", "refused", "damaged"]);

function newScan() {
  return {
    id: crypto.randomUUID(),
    time: "",
    location: "",
    status: "",
    note: "",
  };
}

export function ShipmentScanForm({
  dispatchId,
  readOutput,
  active,
  busy,
  reason,
  onSubmit,
}: {
  dispatchId?: string;
  readOutput: (id: string) => Promise<Row | undefined>;
  active: boolean;
  busy: boolean;
  reason?: string;
  onSubmit: (input: string) => void;
}) {
  const [scans, setScans] = useState(() => [newScan()]);
  const [dispatch, setDispatch] = useState<Row>();
  const [error, setError] = useState("");

  useEffect(() => {
    if (!dispatchId || !active) return;
    let current = true;
    void readOutput(dispatchId)
      .then((output) => {
        if (current) setDispatch(output?.data?.value);
      })
      .catch(() => {
        // The scan form remains usable using the carrier's original tracking record.
      });
    return () => {
      current = false;
    };
  }, [active, dispatchId, readOutput]);

  function editScan(
    id: string,
    field: "time" | "location" | "status" | "note",
    value: string,
  ) {
    setError("");
    setScans((current) =>
      current.map((scan) =>
        scan.id === id ? { ...scan, [field]: value } : scan,
      ),
    );
  }

  function submit() {
    const events = [];
    for (const [index, scan] of scans.entries()) {
      const instant = new Date(`${scan.time}+08:00`);
      const location = scan.location.trim();
      const note = scan.note.trim();
      if (
        !Number.isFinite(instant.getTime()) ||
        !location ||
        !Object.hasOwn(scanStatuses, scan.status)
      ) {
        setError(`请补齐第 ${index + 1} 条记录的扫描时间、地点和物流状态。`);
        return;
      }
      events.push({
        timestamp: instant.toISOString(),
        location,
        status: scan.status,
        ...(note && { note }),
      });
    }
    events.sort((a, b) => a.timestamp.localeCompare(b.timestamp));
    if (!receiptStatuses.has(events.at(-1)?.status ?? "")) {
      setError(
        "最后一条记录还没有签收、拒收或破损结果。请等承运商更新后，再补齐并提交实际记录。",
      );
      return;
    }
    setError("");
    onSubmit(
      `这是当前发货单的真实承运商扫描轨迹。请原样整理为 scan_events：${JSON.stringify({ events })}`,
    );
  }

  if (!active) return null;

  return (
    <ActionForm
      aria-label="录入物流扫描记录"
      onSubmit={(event) => {
        event.preventDefault();
        submit();
      }}
    >
      <p>
        用包裹面单或承运商后台的真实运单号查询物流轨迹，逐条录入扫描时间、地点和状态。时间用北京时间（UTC+8），备注选填。
      </p>
      {dispatch?.waybill_no && (
        <p className="eo-meta">
          承运商 {String(dispatch.carrier_name || dispatch.carrier_code)} ·
          系统发运编号 {String(dispatch.waybill_no)}
        </p>
      )}
      <p>
        最新记录须为已签收、已拒收或已破损。暂无轨迹或仍在揽收、运输、派送时，可保留流程等待承运商更新。
      </p>
      {reason && <p className="eo-meta">上次处理说明：{reason}</p>}
      <div className="eo-step-list">
        {scans.map((scan, index) => (
          <fieldset key={scan.id} className="eo-row">
            <legend>扫描记录 {index + 1}</legend>
            <div className="eo-form">
              <label className="eo-field">
                扫描时间（北京时间）
                <ActionInput
                  required
                  type="datetime-local"
                  step={1}
                  value={scan.time}
                  onChange={(event) =>
                    editScan(scan.id, "time", event.target.value)
                  }
                />
              </label>
              <label className="eo-field">
                扫描地点
                <ActionInput
                  required
                  value={scan.location}
                  onChange={(event) =>
                    editScan(scan.id, "location", event.target.value)
                  }
                />
              </label>
              <label className="eo-field">
                物流状态
                <ActionSelect
                  required
                  value={scan.status}
                  onChange={(event) =>
                    editScan(scan.id, "status", event.target.value)
                  }
                >
                  <option value="">选择承运商记录的状态</option>
                  {Object.entries(scanStatuses).map(([status, label]) => (
                    <option value={status} key={status}>
                      {label}
                    </option>
                  ))}
                </ActionSelect>
              </label>
              <label className="eo-field">
                备注（选填）
                <ActionInput
                  value={scan.note}
                  onChange={(event) =>
                    editScan(scan.id, "note", event.target.value)
                  }
                />
              </label>
            </div>
            {scans.length > 1 && (
              <div className="eo-actions">
                <ActionButton
                  type="button"
                  disabled={busy}
                  onClick={() => {
                    setError("");
                    setScans((current) =>
                      current.filter((entry) => entry.id !== scan.id),
                    );
                  }}
                >
                  移除这条扫描记录
                </ActionButton>
              </div>
            )}
          </fieldset>
        ))}
      </div>
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      <div className="eo-actions">
        <ActionButton
          type="button"
          disabled={busy}
          onClick={() => {
            setError("");
            setScans((current) => [...current, newScan()]);
          }}
        >
          添加扫描记录
        </ActionButton>
        <ActionButton type="submit" disabled={busy}>
          提交扫描记录
        </ActionButton>
      </div>
    </ActionForm>
  );
}
